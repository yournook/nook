//! An earlier task whose changes the task started from has another commit now.
//!
//! What the task did can rest on something that is not so anymore, and no gate of the task
//! shows that, because they ran with the old changes. One that the task was to take in and that
//! conflicts has a [signal of its own](super::base_conflict).

use super::Facts;
use crate::event::{Signal, SignalKind};

pub(super) fn detect(facts: &Facts<'_>) -> Vec<Signal> {
    let open = facts.base_conflict.and_then(|conflict| conflict.taken_in);
    let changed = { facts.started_from.iter() }
        .filter(|earlier| earlier.has_changed() && Some(earlier.task) != open);
    changed
        .map(|earlier| Signal {
            kind: SignalKind::EarlierTaskChanged,
            subject: None,
            detail: earlier.change(),
        })
        .collect()
}

#[cfg(test)]
mod tests;
