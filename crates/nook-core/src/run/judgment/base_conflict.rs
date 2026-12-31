//! The base branch has moved, and Nook could not take it in before the gates because it conflicts.
//!
//! The gates ran on the commit of the task alone. What will be merged is something else, and
//! somebody has to solve the conflict first. Or the merge is there, but not solved in every file.
//! Whoever looks at it also learns whether the agent was asked, or why it could not be.

use nook_protocol::event::{Signal, SignalKind};

use super::Facts;
use crate::run::earlier::event::UpdateConflict;

pub(super) fn detect(facts: &Facts<'_>) -> Vec<Signal> {
    { facts.base_conflict.into_iter() }
        .map(|conflict| Signal {
            kind: SignalKind::BaseConflict,
            subject: None,
            detail: conflict.describe() + &about_agent(conflict, facts.asked_to_solve),
        })
        .collect()
}

/// What there is to say about the agent of a task that still has this `conflict`.
fn about_agent(conflict: &UpdateConflict, was_asked: bool) -> String {
    if was_asked {
        return "; nook asked its agent once, and that did not solve it".to_owned();
    }
    let why = conflict.not_asked.as_ref();
    why.map_or_else(String::new, |why| {
        format!("; its agent could not be asked to solve that: {why}")
    })
}

#[cfg(test)]
mod tests;
