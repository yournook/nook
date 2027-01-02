use std::collections::BTreeSet;

use strum::VariantArray as _;

use super::StoppedBy;
use crate::task::TaskState;
use crate::transition::{Trigger, transitions};

#[test]
fn whatever_stops_a_task_is_known_and_nothing_else_is() {
    for (from, trigger, to) in transitions() {
        let is_stopped = StoppedBy::of(trigger).is_some();
        assert_eq!(
            is_stopped,
            to == TaskState::Error,
            "{from:?} {trigger} {to}"
        );
    }
}

#[test]
fn each_stop_has_a_trigger_of_its_own() {
    let stops = [
        (Trigger::PreparationFailed, "preparation"),
        (Trigger::AgentFailed, "agent"),
        (Trigger::AgentTimedOut, "agent_timeout"),
        (Trigger::WorkUnfinished, "agent_timeout"),
        (Trigger::Interrupted, "person"),
        (Trigger::DaemonCrashed, "daemon"),
        (Trigger::SettingsChanged, "git_settings"),
        (Trigger::CommitFailed, "commit"),
        (Trigger::CheckNotStarted, "gate"),
    ];
    let named: BTreeSet<_> = stops.iter().map(|&(_, name)| name).collect();
    for (trigger, name) in stops {
        let stored = serde_json::to_value(StoppedBy::of(trigger).unwrap()).unwrap();
        assert_eq!(stored, name);
    }
    assert_eq!(named.len(), StoppedBy::VARIANTS.len());
}
