//! The task has no gate, so nothing was checked.

use super::Facts;
use crate::event::{Signal, SignalKind};

/// What the user is told then. It is also in the reason of the task.
pub const NOTHING_CHECKED: &str =
    "nothing was checked, because neither nook.toml nor ~/.nook/nook.toml has a [[gate]]";

pub(super) fn detect(facts: &Facts<'_>) -> Vec<Signal> {
    if !facts.config.config.gates.is_empty() {
        return Vec::new();
    }
    vec![Signal {
        kind: SignalKind::NoGate,
        subject: None,
        detail: NOTHING_CHECKED.to_owned(),
    }]
}

#[cfg(test)]
mod tests;
