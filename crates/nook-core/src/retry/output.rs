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
mod tests {
    use super::{FailedGate, FailedGates, LEFT_OUT, Output, TOTAL_LIMIT, end_of_quote, share};

    fn gate(name: &str, outputs: &[&str]) -> FailedGate {
        let outputs = ["output", "error output"].into_iter().zip(outputs);
        let outputs = outputs.map(|(name, text)| Output {
            name,
            quoted: crate::conversation::quote(text),
            is_cut: false,
        });
        FailedGate {
            line: format!("- {name}"),
            outputs: outputs.collect(),
        }
    }

    #[test]
    fn what_one_does_not_need_goes_to_the_others() {
        for (wants, room, shares) in [
            (&[][..], 10, &[][..]),
            (&[5], 10, &[5]),
            (&[50], 10, &[10]),
            (&[50, 1, 50], 21, &[10, 1, 10]),
            (&[4, 50, 6], 30, &[4, 20, 6]),
            (&[50, 50], 0, &[0, 0]),
            (&[10, 20], 30, &[10, 20]),
        ] {
            assert_eq!(share(wants, room), shares, "{wants:?} in {room}");
        }
    }

    #[test]
    fn the_end_of_a_quote_fits_and_each_line_of_it_is_marked() {
        let quoted = "> one\n>\n> three";
        for (room, end) in [
            (15, quoted),
            (14, "> ne\n>\n> three"),
            (13, "> e\n>\n> three"),
            (12, ">\n> three"),
            (9, ">\n> three"),
            (8, "> three"),
            (7, "> three"),
            (6, "> hree"),
            (3, "> e"),
            (2, ""),
            (0, ""),
        ] {
            assert_eq!(end_of_quote(quoted, room), end, "{room}");
        }
        // A character has three bytes here.
        assert_eq!(end_of_quote("> ああ", 7), "> あ");
    }

    #[test]
    fn everything_is_there_as_long_as_it_fits() {
        let gates = FailedGates(vec![gate("a", &["one", "two"]), gate("b", &[])]);
        let whole = "- a\n\nIts output:\n\n> one\n\nIts error output:\n\n> two\n\n- b";
        assert_eq!(gates.text(whole.len()), whole);

        let less = gates.text(whole.len() - 1);
        assert_eq!(less, format!("- a\n\n- b{LEFT_OUT}"));
    }

    #[test]
    fn a_gate_that_prints_a_lot_leaves_room_for_the_others() {
        let long = "x\n".repeat(TOTAL_LIMIT);
        let gates = FailedGates(vec![
            gate("a", &[&long, "short"]),
            gate("b", &["found it"]),
            gate("c", &[&long, &long]),
        ]);

        let text = gates.text(usize::MAX);

        assert!(
            text.contains("Its error output:\n\n> short\n\n- b"),
            "{text}"
        );
        assert!(text.contains("- b\n\nIts output:\n\n> found it\n\n- c"));
        assert_eq!(text.matches("The end of its output:\n\n> x\n").count(), 2);
        assert_eq!(
            text.matches("The end of its error output:\n\n> x\n")
                .count(),
            1
        );
        assert!(text.ends_with(LEFT_OUT));
        let names = "- a\n\n- b\n\n- c".len();
        let used = text.len() - names;
        assert!((TOTAL_LIMIT - 20..=TOTAL_LIMIT).contains(&used), "{used}");
        // The two long gates have the same.
        let of_a = text.find("\n\n- b").unwrap();
        let of_c = text.len() - LEFT_OUT.len() - text.find("- c").unwrap();
        assert!(of_a.abs_diff(of_c) < 20, "{of_a} {of_c}");
    }

    #[test]
    fn every_gate_is_named_also_without_any_room() {
        let gates = FailedGates(vec![gate("a", &["one"]), gate("b", &["two"])]);
        for room in [0, 8, 9] {
            assert_eq!(gates.text(room), format!("- a\n\n- b{LEFT_OUT}"));
        }
    }
}
