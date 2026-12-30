use std::path::PathBuf;

use nook_protocol::event::{Event, StateChanged, TaskCreated};
use nook_test_support::TempHome;

use super::Trigger;
use crate::records::store::EventStore;
use crate::records::task::TaskState::{
    self, Cleaned, Failed, Preparing, Queued, Running, Verifying,
};
use crate::system::paths::NookDir;

#[test]
fn the_store_records_the_reason_of_every_transition() {
    let temp = TempHome::new();
    let nook = NookDir::new(temp.nook_dir());
    let mut store = EventStore::create(&nook, &"app".parse().unwrap()).unwrap();
    let task = store
        .create_task(|id| {
            TaskCreated::new(
                Trigger::RunAtLimit,
                format!("nook/{id}"),
                PathBuf::from(format!("/n/worktrees/app/nook-{id}")),
                "two tasks are running".to_owned(),
            )
            .unwrap()
        })
        .unwrap();
    let steps = [
        (Trigger::SlotFreed, "task 1 finished"),
        (Trigger::PreparationSucceeded, "setup exited with 0"),
        (Trigger::AgentSucceeded, "agent exited with 0"),
        (Trigger::CheckFailed, "check test exited with 1"),
        (Trigger::Clean, "removed by nook clean"),
    ];
    let mut state = task.state;
    for (trigger, reason) in steps {
        let change = StateChanged::new(state, trigger, reason.to_owned()).unwrap();
        state = store.change_state(task.id, change).unwrap().state;
    }
    assert_eq!(state, Cleaned);

    let recorded: Vec<(TaskState, TaskState, String)> = store
        .events(task.id)
        .unwrap()
        .into_iter()
        .filter_map(|recorded| match recorded.event {
            Event::StateChanged(change) => Some((change.from, change.to, change.reason)),
            _ => None,
        })
        .collect();
    let expected: Vec<(TaskState, TaskState, String)> = [
        (Queued, Preparing, "task 1 finished"),
        (Preparing, Running, "setup exited with 0"),
        (Running, Verifying, "agent exited with 0"),
        (Verifying, Failed, "check test exited with 1"),
        (Failed, Cleaned, "removed by nook clean"),
    ]
    .into_iter()
    .map(|(from, to, reason)| (from, to, reason.to_owned()))
    .collect();
    assert_eq!(recorded, expected);
}
