//! The task has the same files as its base commit.

use super::Facts;
use crate::event::{Signal, SignalKind};

pub(super) fn detect(facts: &Facts<'_>) -> Vec<Signal> {
    if !facts.changes.files.is_empty() {
        return Vec::new();
    }
    vec![Signal {
        kind: SignalKind::NothingChanged,
        subject: None,
        detail: format!(
            "nothing changed compared to the base commit {}",
            facts.changes.base_commit
        ),
    }]
}

#[cfg(test)]
mod tests;
