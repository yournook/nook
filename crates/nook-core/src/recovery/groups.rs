//! The process groups that the steps of an earlier daemon had, of which one may still run.
//!
//! A record says only which ID a group had. The group can have ended since, also long ago if it was
//! that of a teardown, and its ID can be that of another one by then, such as a shell of a person
//! that works in the worktree. So there are three answers, see [`Proof`].
//!
//! **Proven.** The group is stopped. No other group gets the ID while a process of the first one is
//! left in it or in the session of its leader, so one process proves the others:
//!
//! - The process that leads it is the one that Nook started, which its ID and the time of its start
//!   tell ([`ProcessGroupStarted::leader_started`](crate::event::ProcessGroupStarted)).
//! - Or a process of it has the environment of the task.
//! - Or a process of it has the file open that everything inherits from the step
//!   ([`ProcessGroupStarted::mark`](crate::event::ProcessGroupStarted)). An agent on a terminal
//!   gets a hangup when the daemon dies, so it has often ended, and only its jobs are left.
//!
//! Each signal comes right after a list of the processes that proves the group again. One of them
//! that was in it when it was proven, and still is, is enough.
//!
//! **Gone.** Another process has the ID of the leader, for the same reason. Nothing of the step runs,
//! and what has the ID now is nobody's business.
//!
//! **Not known.** The leader has ended, or nobody knows when it started, and nothing else tells. What
//! runs goes on, and is recorded as left running, for a person to see. Its processes are
//! recorded without the time of their start, as an older version of Nook did it. So nothing takes them
//! for those of the task, no later daemon either, and the temporary files stay until the computer
//! starts again, see [`RecordedLeft`](crate::left::recorded).

#[cfg(test)]
mod tests;

use std::io;
use std::path::Path;
use std::time::Duration;

use rustix::process::Signal;
use tokio::time::{Instant, sleep};

use super::event::Leader;
use crate::event::{LeftProcess, ProcessesLeft};
use crate::left::group::{Members, Patience, Proof, Recorded, members_now, members_of};
use crate::left::stop::Owner;
use crate::store::EventStore;
use crate::supervisor::{GRACE, KILL_DEADLINE, ProcessGroup, wait_until_gone};
use crate::task::TaskId;
use crate::task_dir::Whose;
use crate::task_log::Step;

/// How long is waited between SIGKILL and the look whether it was enough. On macOS, it can miss a
/// process that is being forked at that moment.
const PAUSE: Duration = Duration::from_millis(10);

/// A process group that may be that of `step`.
pub(super) struct Group {
    task: TaskId,
    step: Step,
    orphan: ProcessGroup,
    /// Whose environment proves it, and the leader that does.
    owner: Owner,
    /// The other thing that proves it, see [`Leader::mark`].
    mark: Option<String>,
    proof: Proof,
    /// Whether it got SIGTERM. Nothing gets SIGKILL before.
    is_told: bool,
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
        let mark = leader.mark;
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
            mark,
            proof: Proof::Unknown,
            is_told: false,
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
        let is_proven = self.proof == Proof::Proven;
        if !is_proven {
            for process in &mut processes {
                process.started = None;
            }
        }
        let step = self.step.id();
        tracing::warn!(%task, step, pgid, is_proven, ?processes, "a step of an earlier daemon may still run");
        if let Err(error) = store.record_processes_left(task, ProcessesLeft { step, processes }) {
            tracing::error!(%task, %error, "could not record that a step may still run");
        }
    }
}

/// Stops those of `groups` that are proven, all at once, and finds out what may still run of each. If
/// `knows_boot` is false, nothing is stopped.
pub(super) async fn stop(groups: Vec<&mut Group>, knows_boot: bool) {
    stop_after(members_of, groups, knows_boot, GRACE).await;
}

/// Finds out what may still run of each of `groups`, and stops nothing.
pub(super) async fn look_at(mut groups: Vec<&mut Group>) {
    look(members_of, &mut groups, &mut Patience::new()).await;
}

/// Does what [`stop`] says, for groups that get `grace` between the two signals.
///
/// To `ask` can take seconds, in which a group can end and its ID be given out again. So what it proved
/// only counts for a signal if a list that is made right before that proves it again.
async fn stop_after(
    ask: impl AsyncFn(&[Recorded<'_>], &mut Patience) -> io::Result<Vec<Members>>,
    mut groups: Vec<&mut Group>,
    knows_boot: bool,
    grace: Duration,
) {
    let mut patience = Patience::new();
    look(&ask, &mut groups, &mut patience).await;
    if !knows_boot || groups.iter().all(|it| it.proof != Proof::Proven) {
        return;
    }
    look(members_now, &mut groups, &mut patience).await;
    let mut told = Vec::new();
    for it in &mut groups {
        if it.proof == Proof::Proven {
            it.orphan.send(Signal::TERM);
            it.is_told = true;
            told.push(it.orphan.clone());
        }
    }
    let pgids: Vec<_> = told.iter().map(ProcessGroup::id).collect();
    tracing::info!(?pgids, "stopping the process groups of an earlier daemon");
    wait_until_gone(&mut told, grace).await;
    look(members_now, &mut groups, &mut patience).await;
    let deadline = Instant::now() + KILL_DEADLINE;
    while groups.iter().any(|it| it.is_told && it.left.is_some()) {
        // What was known of a group can have ended, and what it started since is still of the step.
        look(&ask, &mut groups, &mut patience).await;
        look(members_now, &mut groups, &mut patience).await;
        let to_kill = { groups.iter() }.filter(|it| it.is_told && it.proof == Proof::Proven);
        let to_kill: Vec<_> = to_kill.collect();
        if to_kill.is_empty() {
            break;
        }
        let pgids: Vec<_> = to_kill.iter().map(|it| it.orphan.id()).collect();
        if Instant::now() >= deadline {
            tracing::error!(
                ?pgids,
                "could not stop the process groups of an earlier daemon"
            );
            break;
        }
        tracing::warn!(?pgids, "process groups ignored SIGTERM; sending SIGKILL");
        for it in to_kill {
            let ids = it.left.iter().flatten().map(|process| process.pid);
            it.orphan.kill_groups_of(ids);
        }
        sleep(PAUSE).await;
        look(members_now, &mut groups, &mut patience).await;
    }
}

/// Lets `ask` find out what runs of `groups` now, and which of them are proven.
async fn look(
    ask: impl AsyncFn(&[Recorded<'_>], &mut Patience) -> io::Result<Vec<Members>>,
    groups: &mut [&mut Group],
    patience: &mut Patience,
) {
    if groups.is_empty() {
        return;
    }
    let recorded = groups.iter().map(|it| Recorded {
        group: &it.orphan,
        owner: &it.owner,
        mark: it.mark.as_deref(),
        proven: match &it.left {
            Some(left) if it.proof == Proof::Proven => left,
            _ => &[],
        },
    });
    let recorded: Vec<_> = recorded.collect();
    let found = ask(&recorded, patience).await;
    take(groups, found);
}

/// Takes in what was `found` of `groups`, in their order. If nothing could be found out, each that is
/// there may still run, unless it is gone for certain.
///
/// One that is gone never comes back, whatever is found of what has its ID.
fn take(groups: &mut [&mut Group], found: io::Result<Vec<Members>>) {
    let found = found.unwrap_or_else(|error| {
        tracing::warn!(%error, "could not list the processes of an earlier daemon");
        groups.iter().map(|_| Members::default()).collect()
    });
    for (it, found) in groups.iter_mut().zip(found) {
        if [it.proof, found.proof].contains(&Proof::Gone) {
            (it.proof, it.left) = (Proof::Gone, None);
            continue;
        }
        it.proof = found.proof;
        let may_run = !found.processes.is_empty() || it.orphan.may_run();
        it.left = may_run.then_some(found.processes);
    }
}
