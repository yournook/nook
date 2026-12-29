//! What the agent of a task is told that is to solve a conflict with the base branch before the
//! gates.
//!
//! It has just ended, and goes on in the same conversation. So it is told only what is new, with the
//! same words and the same rules as an agent that a person lets fix that conflict.

use super::{RULES, merge, part, room, solve, with_added, with_base};
use crate::Error;
use crate::earlier::event::UpdateConflict;
use crate::task::TaskId;

/// The text for the agent of the task `id`, whose branch is `branch` and has the `conflict`. The
/// `undelivered` prompts are those of the user that no agent got yet.
///
/// # Errors
///
/// Fails if an agent cannot get all of it.
pub(crate) fn to_solve(
    id: TaskId,
    branch: &str,
    conflict: &UpdateConflict,
    undelivered: &[String],
) -> Result<String, Error> {
    let base = { conflict.base.as_ref() }.map_or_default(ToString::to_string);
    let text = format!(
        "You go on with task {id}, in this worktree and on the branch {branch}. What you changed is \
         committed there. Nook wanted to merge the last changes of {base} before the gates run, and \
         there is a conflict. You are asked once to solve it. Then the gates run.\n\n{RULES}"
    );
    let limit = room::of_files(text.len());
    let body = merge(conflict, &with_base(&base), &base, limit);
    let text = text + &part(&solve(&base), &body);
    with_added(&text, undelivered.iter().map(String::as_str))
}

#[cfg(test)]
mod tests;
