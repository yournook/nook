use std::time::Duration;

use nook_protocol::event::{DiffSummary, SignalKind};

use super::super::Facts;
use super::super::tests::facts;
use super::detect;
use crate::records::config::{ConfigFile, Gate, OnFail};

#[test]
fn only_a_task_without_a_gate_was_not_checked() {
    let changes = DiffSummary {
        base_commit: "ba5e".to_owned(),
        files: Vec::new(),
        skips_ci: Some(false),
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
            file: ConfigFile::Home,
        });
        let config = &config;
        assert_eq!(detect(&Facts { config, ..*facts }), []);
    });
}
