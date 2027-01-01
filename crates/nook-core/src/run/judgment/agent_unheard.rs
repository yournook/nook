//! The hook of the agent did not run, for example because a setting turns hooks off or a new
//! version ignores them. So nothing that it did was seen, and nothing could have been refused.

use nook_protocol::event::{Signal, SignalKind, Subject};

use super::Facts;

pub(super) fn detect(facts: &Facts<'_>) -> Vec<Signal> {
    facts
        .unheard
        .iter()
        .map(|(run, unheard)| Signal {
            kind: SignalKind::AgentUnheard,
            subject: Some(Subject::Agent { run: *run }),
            detail: format!(
                "{} never told nook in run {run} that it had started, so nook does not know what \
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
