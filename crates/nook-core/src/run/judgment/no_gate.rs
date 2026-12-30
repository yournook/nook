//! The task has no gate, so nothing was checked.

use nook_protocol::event::{Signal, SignalKind};

use super::Facts;

pub use nook_protocol::judgment::no_gate::*;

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
