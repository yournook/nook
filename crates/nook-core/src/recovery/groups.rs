//! The process groups that the steps of an earlier daemon had, of which one may still run.
//!
//! A record says only which ID a group had. The group can have ended since, also long ago if it was
//! that of a teardown, and its ID can be that of another one by then, such as a shell of a person
//! that works in the worktree. So a group is stopped only if it is proven to be that of the step:
//!
//! - The process that leads it is the one that Nook started, which its ID and the time of its start
//!   tell ([`ProcessGroupStarted::leader_started`](crate::event::ProcessGroupStarted)).
//! - Or a process of it has the environment of the task. No other group gets the ID while a process
//!   of the first one is left, so that one also proves the others.
//!
//! What is not proven goes on, and is recorded as left running, for a person to see. Its processes are
//! recorded without the time of their start, as an older version of Nook did it. So nothing takes them
//! for those of the task, no later daemon either, and the temporary files stay until the computer
//! starts again, see [`RecordedLeft`](crate::left::recorded).

#[cfg(test)]
mod tests;

use std::io;
use std::path::Path;

use super::event::Leader;
use crate::event::{LeftProcess, ProcessesLeft};
use crate::left::group::{Members, members_of};
use crate::left::stop::Owner;
use crate::store::EventStore;
use crate::supervisor::{GRACE, ProcessGroup, terminate};
use crate::task::TaskId;
use crate::task_dir::Whose;
use crate::task_log::Step;

/// A process group that may be that of `step`.
pub(super) struct Group {
    task: TaskId,
    step: Step,
    orphan: ProcessGroup,
    /// Whose environment proves it, and the leader that does.
    owner: Owner,
    is_proven: bool,
    /// What may still run of it, once somebody has looked. Empty if nobody can say what.
    left: Option<Vec<LeftProcess>>,
}

impl Group {
    /// The group of `leader`, which was recorded for the `step` of `task`. Its processes work for
    /// `whose` in `worktree`. `None` if no group can have the ID.
    pub(super) fn new(
        (task, step): (TaskId, Step),
        leader: Leader,
        whose: Whose,
        worktree: &Path,
    ) -> Option<Self> {
        let leader = LeftProcess {
            pid: leader.pgid,
            command: String::new(),
            started: leader.started,
        };
        Some(Self {
            task,
            step,
            orphan: ProcessGroup::orphan(leader.pid)?,
            owner: Owner::new(whose, worktree, worktree, vec![leader]),
            is_proven: false,
            left: None,
        })
    }

    /// That a process of `task` may still run, if this is a group of it and one may.
    pub(super) fn still_runs(&self, task: TaskId) -> Option<String> {
        let may_run = self.task == task && self.left.is_some();
        may_run.then(|| format!("its process group {} may still run", self.orphan.id()))
    }

    /// Records in `store` what may still run of the group, if something may.
    pub(super) fn record(self, store: &mut EventStore) {
        let (task, pgid) = (self.task, self.orphan.id());
        let Some(mut processes) = self.left else {
            return;
        };
        if !self.is_proven {
            for process in &mut processes {
                process.started = None;
            }
        }
        let (step, is_proven) = (self.step.id(), self.is_proven);
        tracing::warn!(%task, step, pgid, is_proven, ?processes, "a step of an earlier daemon may still run");
        if let Err(error) = store.record_processes_left(task, ProcessesLeft { step, processes }) {
            tracing::error!(%task, %error, "could not record that a step may still run");
        }
    }
}

/// Stops those of `groups` that are proven, all at once, and finds out what may still run of each. If
/// `knows_boot` is false, nothing is stopped.
pub(super) async fn stop(mut groups: Vec<&mut Group>, knows_boot: bool) {
    look(&mut groups).await;
    let to_stop = groups.iter().filter(|it| knows_boot && it.is_proven);
    let to_stop: Vec<_> = to_stop.map(|it| it.orphan.clone()).collect();
    if to_stop.is_empty() {
        return;
    }
    let pgids: Vec<_> = to_stop.iter().map(ProcessGroup::id).collect();
    tracing::info!(?pgids, "stopping the process groups of an earlier daemon");
    if let Err(error) = terminate(to_stop, GRACE).await {
        tracing::error!(%error, "could not stop the process groups of an earlier daemon");
    }
    look(&mut groups).await;
}

/// Finds out what runs of `groups` now, and which of them are proven.
async fn look(groups: &mut [&mut Group]) {
    if groups.is_empty() {
        return;
    }
    let of = groups.iter().map(|it| (&it.orphan, &it.owner)).collect();
    let found = members_of(of).await;
    take(groups, found);
}

/// Takes in what was `found` of `groups`, in their order. One that was proven before stays so,
/// because its leader ends first. If nothing could be found out, each that is there may still run.
fn take(groups: &mut [&mut Group], found: io::Result<Vec<Members>>) {
    let found = found.unwrap_or_else(|error| {
        tracing::warn!(%error, "could not list the processes of an earlier daemon");
        groups.iter().map(|_| Members::default()).collect()
    });
    for (it, found) in groups.iter_mut().zip(found) {
        if found.is_proven {
            it.is_proven = true;
        }
        let may_run = !found.processes.is_empty() || it.orphan.may_run();
        it.left = may_run.then_some(found.processes);
    }
}
