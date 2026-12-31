//! The gates ran on the commit of the task alone, and what will be merged is something else. Or the
//! merge is there, but not solved in every file.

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
