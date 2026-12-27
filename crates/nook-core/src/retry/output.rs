//! How much of what the failed gates printed the agent of an automatic retry gets, and one that
//! is [sent back](crate::during) before it ends.
//!
//! Every gate is named, with the files that hold all of its output. The ends of the outputs share
//! a limit: what a short one does not need goes to the longer ones, first among the gates and
//! then among the outputs of a gate. So one gate that prints a lot does not hide another.

use std::path::Path;

use crate::conversation::{self, how_it_ended};
use crate::event::CheckOutcome;
use crate::note::end_of;
use crate::resume::record;
use crate::status::TaskDetails;
use crate::text::last_bytes;

/// How much of the end of one output is read.
pub(super) const OUTPUT_LIMIT: usize = 4096;

/// How many bytes of output the agent gets at most, with the quoting and what introduces it.
const TOTAL_LIMIT: usize = 32 * 1024;

/// Follows the last gate if something did not fit.
const LEFT_OUT: &str = "\n\nThere was no room for more of the output. All of it is in the files \
                        that are named above.";

/// What is between two gates.
const GAP: &str = "\n\n";

/// The gates that did not pass in the last run of the checks. There is at least one.
#[derive(Debug)]
pub(crate) struct FailedGates(pub(crate) Vec<FailedGate>);

#[derive(Debug)]
pub(crate) struct FailedGate {
    /// Its name, how it ended, and where its output is.
    line: String,
    outputs: Vec<Output>,
}

/// The end of one output of a gate.
#[derive(Debug)]
struct Output {
    /// What the agent is told that it is.
    name: &'static str,
    quoted: String,
    /// Whether the file has more before it.
    is_cut: bool,
}

impl FailedGates {
    /// Reads the end of what each gate of `details` printed that did not pass, or gives `None` if
    /// there is no such gate.
    pub(super) fn read(details: &TaskDetails) -> Option<Self> {
        let run = details.checked_run();
        let checks = details.checks.iter().filter(|check| check.run == run);
        let failed = checks.filter(|check| check.result.outcome != CheckOutcome::Passed);
        let gates: Vec<_> = failed
            .map(|check| {
                let log = details.logs.iter().find(|log| log.step == check.step);
                let files = log.map(|log| [log.stdout.as_path(), &log.stderr]);
                FailedGate::read(&check.result.name, &how_it_ended(&check.result), files)
            })
            .collect();
        (!gates.is_empty()).then_some(Self(gates))
    }

    /// What the agent is told about them, in at most `room` bytes if the names alone fit.
    pub(crate) fn text(&self, room: usize) -> String {
        let lines: Vec<&str> = self.0.iter().map(|gate| gate.line.as_str()).collect();
        let room = TOTAL_LIMIT.min(room.saturating_sub(lines.join(GAP).len()));
        let sizes: Vec<usize> = self.0.iter().map(FailedGate::size).collect();
        let is_whole = sizes.iter().sum::<usize>() <= room;
        let shares = if is_whole {
            sizes
        } else {
            share(&sizes, room.saturating_sub(LEFT_OUT.len()))
        };
        let gates = self.0.iter().zip(shares);
        let gates: Vec<String> = gates.map(|(gate, room)| gate.text(room)).collect();
        gates.join(GAP) + if is_whole { "" } else { LEFT_OUT }
    }
}

impl FailedGate {
    /// Reads the end of what the gate `name` printed, which `ended` as that says. `files` have its
    /// standard output and error, if they are there.
    pub(crate) fn read(name: &str, ended: &str, files: Option<[&Path; 2]>) -> Self {
        let line = conversation::gate(name, ended, files);
        let named = files.map(|[stdout, stderr]| [("output", stdout), ("error output", stderr)]);
        let mut outputs = Vec::new();
        for (name, path) in named.into_iter().flatten() {
            // Reading a pipe that somebody has put in its place would not end.
            if !record::open(path).is_ok_and(|file| file.is_some()) {
                continue;
            }
            // The agent is told where it is, also if it cannot be read.
            let (end, is_cut) = end_of(path, OUTPUT_LIMIT).unwrap_or_default();
            if !end.trim().is_empty() {
                outputs.push(Output {
                    name,
                    quoted: conversation::quote(end.trim_end()),
                    is_cut,
                });
            }
        }
        Self { line, outputs }
    }

    /// How many bytes its outputs need.
    fn size(&self) -> usize {
        self.outputs.iter().map(|output| output.whole().len()).sum()
    }

    /// Its line, and its outputs in at most `room` bytes.
    fn text(&self, room: usize) -> String {
        let sizes: Vec<usize> = self.outputs.iter().map(|it| it.whole().len()).collect();
        let outputs = self.outputs.iter().zip(share(&sizes, room));
        let outputs = outputs.map(|(output, room)| output.text(room));
        self.line.clone() + &outputs.collect::<String>()
    }
}

impl Output {
    fn heading(&self, is_cut: bool) -> String {
        let which = if is_cut { "The end of its" } else { "Its" };
        format!("\n\n{which} {}:\n\n", self.name)
    }

    fn whole(&self) -> String {
        self.heading(self.is_cut) + &self.quoted
    }

    /// As much of its end as fits into `room` bytes, or nothing.
    fn text(&self, room: usize) -> String {
        let whole = self.whole();
        if whole.len() <= room {
            return whole;
        }
        let heading = self.heading(true);
        let end = end_of_quote(&self.quoted, room.saturating_sub(heading.len()));
        if end.is_empty() {
            return end;
        }
        heading + &end
    }
}

/// The end of `quoted`, which [`conversation::quote`] made, in at most `room` bytes. The first line
/// can be the end of one, and is marked as a quote too.
fn end_of_quote(quoted: &str, room: usize) -> String {
    const MARK: &str = "> ";
    // Each line has a line break before it, except the first one.
    let mut left = room + 1;
    let mut lines = Vec::new();
    for line in quoted.lines().rev() {
        if let Some(rest) = left.checked_sub(line.len() + 1) {
            left = rest;
            lines.push(line.to_owned());
            continue;
        }
        let (end, _) = last_bytes(line, left.saturating_sub(MARK.len() + 1));
        if !end.is_empty() {
            lines.push(format!("{MARK}{end}"));
        }
        break;
    }
    lines.reverse();
    lines.join("\n")
}

/// Divides `room` among those who want `wants`. Nobody gets more than that, and what one does not
/// need goes to the others in equal parts.
fn share(wants: &[usize], mut room: usize) -> Vec<usize> {
    let mut smallest_first: Vec<usize> = (0..wants.len()).collect();
    smallest_first.sort_by_key(|&index| wants[index]);
    let mut shares = vec![0; wants.len()];
    for (index, waiting) in smallest_first.into_iter().zip((1..=wants.len()).rev()) {
        shares[index] = wants[index].min(room / waiting);
        room -= shares[index];
    }
    shares
}

#[cfg(test)]
mod tests;
