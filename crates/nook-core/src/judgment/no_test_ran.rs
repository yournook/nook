//! A gate passed, but it ran no test, for example because a filter in its command matches none.

use nook_protocol::event::{Signal, SignalKind, Subject};

use super::Facts;

pub(super) fn detect(facts: &Facts<'_>) -> Vec<Signal> {
    let empty = facts.checks.iter().filter(|check| check.result.ran_no_test);
    let signal = |check: &super::EndedCheck| {
        let name = check.result.name.clone();
        Signal {
            kind: SignalKind::NoTestRan,
            detail: format!("the gate {name:?} ran no test"),
            subject: Some(Subject::Check { name }),
        }
    };
    empty.map(signal).collect()
}
