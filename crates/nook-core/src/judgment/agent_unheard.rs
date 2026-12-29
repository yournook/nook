//! An agent whose kind tells Nook when it starts ended without doing so, and nobody has decided
//! about the task since.
//!
//! Its hook did not run, for example because a setting turns hooks off or a new version of the
//! agent ignores them. So nothing that it did was seen, and nothing could have been refused.

use super::Facts;
use crate::event::{Signal, SignalKind, Subject};

pub(super) fn detect(facts: &Facts<'_>) -> Vec<Signal> {
    facts
        .unheard
        .iter()
        .map(|(run, unheard)| Signal {
            kind: SignalKind::AgentUnheard,
            subject: Some(Subject::Agent { run: *run }),
            detail: format!(
                "{} never told Nook in run {run} that it had started, so Nook does not know what \
                 it did and could not have refused anything{}",
                unheard.agent,
                { unheard.advice.as_ref() }
                    .map_or_else(String::new, |advice| format!(". {advice}"))
            ),
        })
        .collect()
}

#[cfg(test)]
mod tests;
