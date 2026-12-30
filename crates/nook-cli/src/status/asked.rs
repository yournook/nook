//! What a task was asked, part by part, in the details of `nook status`.

use std::fmt::Write as _;

use nook_core::records::status::AgentReport;
use nook_protocol::requests::{AskedBy, AskedPart};

use super::indented;

/// Whether `asked` is only what the user wrote for the first run, which is with that run.
fn is_only_the_first(asked: &[AskedPart]) -> bool {
    matches!(asked, [one] if one.by == AskedBy::User && one.run == Some(1))
}

/// Each part, with who wrote it and for which run, in the order in which it was added.
pub(super) fn sections(asked: &[AskedPart]) -> String {
    let mut text = String::new();
    if is_only_the_first(asked) {
        return text;
    }
    for part in asked {
        let _ = write!(
            text,
            "\nasked by {}\n{}",
            part.origin(),
            indented(&part.text)
        );
    }
    text
}

/// Whether [`sections`] has the prompt of `run`, so that it is not shown twice.
pub(super) fn has_prompt_of(asked: &[AskedPart], run: &AgentReport) -> bool {
    let is_that =
        |part: &AskedPart| part.run == Some(run.run) && Some(&part.text) == run.prompt.as_ref();
    !is_only_the_first(asked) && asked.iter().any(is_that)
}

#[cfg(test)]
mod tests;
