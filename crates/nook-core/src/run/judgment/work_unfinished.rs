//! The agent ended because it was told to, and not because it was done. It can have put the work into
//! a state that passes the gates although something is missing.

use nook_protocol::event::{Signal, SignalKind, Subject};

use super::Facts;

pub(super) fn detect(facts: &Facts<'_>) -> Vec<Signal> {
    let signal = facts.unfinished.map(|run| Signal {
        kind: SignalKind::WorkUnfinished,
        subject: Some(Subject::Agent { run }),
        detail: describe(run),
    });
    signal.into_iter().collect()
}

pub(crate) fn describe(run: u32) -> String {
    format!(
        "the agent of run {run} was told that its time was nearly over, and ended without saying \
         that everything is done"
    )
}

#[cfg(test)]
mod tests;
