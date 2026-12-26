//! A teardown that ran when the earlier daemon ended.
//!
//! Its task is over already, so unlike the other steps, it leaves no active task behind. It goes on
//! in the worktree, where the next teardown of the task would run beside it.
//!
//! Its record can also be old: the teardown can have ended long ago, and the worktree stayed, for
//! example because it was locked. The ID of its process group can be that of another one by then, such
//! as a shell of a person that works in the worktree. So the group is stopped only if the process that
//! leads it is the one that Nook started, which its ID and the time of its start tell
//! ([`ProcessGroupStarted::leader_started`]). Otherwise the group may be the teardown or not, also if
//! its leader has ended. Then nothing is stopped, and its processes are recorded as left running.

#[cfg(test)]
mod tests;

use crate::Error;
use crate::event::{Event, LeftProcess, ProcessGroupStarted, ProcessesLeft};
use crate::left::group::processes_in;
use crate::store::EventStore;
use crate::supervisor::{GRACE, ProcessGroup, terminate};
use crate::task::Task;
use crate::task_log::Step;

/// A teardown that may still run.
#[derive(Debug)]
pub(super) struct Teardown {
    task: Task,
    group: ProcessGroupStarted,
}

/// The teardown of `task`, which is not active, that may still run, if there is one. It cannot be one
/// of another `boot`.
pub(super) fn find(
    store: &EventStore,
    task: Task,
    boot: Option<&str>,
) -> Result<Option<Teardown>, Error> {
    // A task is closed only after its teardown.
    if task.state.is_closed() {
        return Ok(None);
    }
    let events = store.events(task.id)?.into_iter();
    let group = last_group(events.map(|recorded| recorded.event));
    let group = group.filter(|group| boot.is_none_or(|boot| boot == group.boot_id));
    Ok(group.map(|group| Teardown { task, group }))
}

/// The process group that was started last in `events`, unless it was that of a run that has ended
/// since, or what it left is recorded already.
fn last_group(events: impl Iterator<Item = Event>) -> Option<ProcessGroupStarted> {
    let mut last = None;
    for event in events {
        match event {
            Event::ProcessGroupStarted(group) => last = Some(group),
            Event::StateChanged(change) if change.from.is_active() => last = None,
            Event::ProcessesLeft(_) => last = None,
            _ => {}
        }
    }
    last
}

/// Stops each of `teardowns` that still runs, or records in `store` that it may. If the ID of this
/// boot is not known, nothing is stopped.
pub(super) async fn stop(teardowns: Vec<Teardown>, store: &mut EventStore, knows_boot: bool) {
    for teardown in teardowns {
        teardown.stop(store, knows_boot).await;
    }
}

/// Whether one of `processes` is the leader of the group that was `recorded`, and not another one
/// that got its ID later.
fn has_leader(processes: &[LeftProcess], recorded: &ProcessGroupStarted) -> bool {
    recorded.leader_started.is_some()
        && processes.iter().any(|process| {
            process.pid == recorded.pgid && process.started == recorded.leader_started
        })
}

impl Teardown {
    async fn stop(self, store: &mut EventStore, knows_boot: bool) {
        let Self {
            task,
            group: recorded,
        } = self;
        let Some(group) = ProcessGroup::orphan(recorded.pgid).filter(ProcessGroup::may_run) else {
            return;
        };
        let pgid = group.id();
        let mut runs = processes_in(&group).await;
        if knows_boot
            && let Ok(processes) = &runs
            && has_leader(processes, &recorded)
        {
            tracing::info!(task = %task.id, pgid, "stopping the teardown of an earlier daemon");
            if let Err(error) = terminate(vec![group.clone()], GRACE).await {
                tracing::error!(task = %task.id, %error, "could not stop a teardown");
            }
            runs = processes_in(&group).await;
        }
        let processes = runs.unwrap_or_else(|error| {
            tracing::warn!(task = %task.id, %error, "could not find the processes of a teardown");
            Vec::new()
        });
        if !group.may_run() {
            return;
        }
        record(store, &task, pgid, processes);
    }
}

/// Records that `processes` of the group `pgid` may be left of the teardown of `task`.
fn record(store: &mut EventStore, task: &Task, pgid: u32, processes: Vec<LeftProcess>) {
    tracing::warn!(task = %task.id, pgid, ?processes, "a teardown of an earlier daemon may still run");
    let left = ProcessesLeft {
        step: Step::Teardown.id(),
        processes,
    };
    if let Err(error) = store.record_processes_left(task.id, left) {
        tracing::error!(task = %task.id, %error, "could not record that a teardown may still run");
    }
}
