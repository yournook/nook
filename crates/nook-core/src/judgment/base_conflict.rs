//! The base branch has moved, and Nook could not take it in before the gates because it conflicts.
//!
//! The gates ran on the commit of the task alone. What will be merged is something else, and
//! somebody has to solve the conflict first.

use super::Facts;
use crate::event::{Signal, SignalKind};

pub(super) fn detect(facts: &Facts<'_>) -> Vec<Signal> {
    { facts.base_conflict.into_iter() }
        .map(|conflict| Signal {
            kind: SignalKind::BaseConflict,
            subject: None,
            detail: conflict.describe(),
        })
        .collect()
}

#[cfg(test)]
mod tests;
