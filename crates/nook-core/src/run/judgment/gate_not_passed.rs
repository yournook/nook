//! A gate that does not fail the task did not pass.

use nook_protocol::event::{Signal, SignalKind, Subject};

use super::Facts;
use crate::records::config::OnFail;

pub(super) fn detect(facts: &Facts<'_>) -> Vec<Signal> {
    let signal = |check: &super::EndedCheck| {
        let failure = check.failure_with(OnFail::Review)?;
        Some(Signal {
            kind: SignalKind::GateNotPassed,
            subject: Some(Subject::Check {
                name: check.result.name.clone(),
            }),
            detail: format!("the gate {failure}"),
        })
    };
    facts.checks.iter().filter_map(signal).collect()
}
