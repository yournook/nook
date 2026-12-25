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
mod tests {
    use std::time::Duration;

    use super::super::Facts;
    use super::super::tests::facts;
    use super::detect;
    use crate::config::{ConfigFile, Gate, OnFail};
    use crate::event::{DiffSummary, SignalKind};

    #[test]
    fn only_a_task_without_a_gate_was_not_checked() {
        let changes = DiffSummary {
            base_commit: "ba5e".to_owned(),
            files: Vec::new(),
        };
        facts(&changes, |facts| {
            let found: Vec<_> = detect(facts).iter().map(|signal| signal.kind).collect();
            assert_eq!(found, [SignalKind::NoGate]);

            let mut config = facts.config.clone();
            config.config.gates.push(Gate {
                name: "test".to_owned(),
                command: "true".to_owned(),
                timeout: Duration::from_secs(1),
                on_fail: OnFail::Fail,
                exclusive: false,
                during: false,
                file: ConfigFile::Home,
            });
            let config = &config;
            assert_eq!(detect(&Facts { config, ..*facts }), []);
        });
    }
}
