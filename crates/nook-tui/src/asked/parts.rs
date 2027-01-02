//! What a task was asked besides the prompts of its runs.

use nook_protocol::requests::AskedPart;
use nook_protocol::status::{AgentReport, TaskDetails};
use nook_words::say;

use super::{Line, all_lines, blank, quiet};
use crate::doc::LineKind;

/// What the user wrote when they started `run` is with that run.
fn is_prompt_of(part: &AskedPart, run: &AgentReport) -> bool {
    part.run == Some(run.run) && run.prompt.as_ref() == Some(&part.text)
}

/// `None` if it is the prompt of a run, and was not added for an automatic retry.
pub(super) fn added_last(details: &TaskDetails) -> Option<&str> {
    let last = details.asked.last()?;
    let has_run = { details.agent_runs.iter() }.any(|run| is_prompt_of(last, run));
    (!has_run).then_some(last.text.as_str())
}

pub(super) fn for_the_next_run(asked: &[AskedPart]) -> Vec<Line> {
    let waits = asked.iter().filter(|part| part.run.is_none());
    let mut lines = Vec::new();
    for part in waits {
        lines.push((
            LineKind::File,
            say!("From {origin}", origin = part.origin()),
        ));
        lines.extend(all_lines(LineKind::Plain, &part.text));
        lines.push(blank());
    }
    lines
}

/// Leaves out what the prompt of `run` has: that of a fix has it, and that of an automatic retry is
/// empty.
pub(super) fn added_for(asked: &[AskedPart], run: &AgentReport) -> Vec<Line> {
    let prompt = run.prompt.as_deref().unwrap_or_default();
    let of_run =
        |part: &&AskedPart| part.run == Some(run.run) && !prompt.contains(part.text.trim());
    let mut lines = Vec::new();
    for part in asked.iter().filter(of_run) {
        lines.push(quiet(say!("The user added for this run:")));
        lines.extend(all_lines(LineKind::Plain, &part.text));
    }
    lines
}

pub(super) fn in_order(asked: &[AskedPart]) -> Vec<Line> {
    if asked.len() < 2 {
        return Vec::new();
    }
    let mut lines = vec![
        blank(),
        (LineKind::File, say!("In the order it was asked").to_owned()),
    ];
    for (number, part) in (1..).zip(asked) {
        let first = part.text.trim_start().lines().next().unwrap_or_default();
        let row = format!("{number}  {}: {first}", part.origin());
        lines.push((LineKind::Plain, row));
    }
    lines
}

#[cfg(test)]
mod tests;
