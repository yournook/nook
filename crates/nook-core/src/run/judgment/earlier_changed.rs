//! What the task did can rest on something that is not so anymore, and no gate shows that, because
//! they ran with the old changes.

use nook_protocol::event::{Signal, SignalKind};

use super::Facts;

pub(super) fn detect(facts: &Facts<'_>) -> Vec<Signal> {
    { facts.started_from.iter() }
        .filter(|earlier| earlier.has_changed())
        .map(|earlier| Signal {
            kind: SignalKind::EarlierTaskChanged,
            subject: None,
            detail: earlier.change(),
        })
        .collect()
}

#[cfg(test)]
mod tests;
