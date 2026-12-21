//! A person approving or rejecting a task that needs review.
//!
//! One decision covers the whole task, with every signal it has. It records who
//! decided, why, and about which commit, so that the commit that was checked is
//! the one that was decided about.

pub(crate) mod event;
pub(crate) mod protocol;

use std::path::Path;

use crate::Error;
use crate::branch::ensure_at;
use crate::event::{Decider, Decision, Event, RecordedEvent, StateChanged, Verdict, current_run};
use crate::lock::ProjectLock;
use crate::store::EventStore;
#[cfg(doc)]
use crate::subscription::TaskOverview;
use crate::task::{Task, TaskId, TaskState};

/// Records that a person decided `verdict` about task `id`, which moves it to
/// Passed or Failed.
///
/// `shown` is the run whose results the person saw, as in [`TaskOverview::runs`], and the
/// decision is refused if it is not the last one. The commit would not tell, because a
/// recheck judges the same one again.
///
/// The decision is about the last commit recorded for the task. An approval
/// also needs the task branch to still point to that commit, so that nothing
/// that was not checked is approved; a rejection does not, because it changes
/// no code. Nothing is merged, and the worktree and the branch stay.
///
/// `repo` is any path inside the repository, and `lock` the lock file of the
/// project, from [`NookDir::project_lock`](crate::paths::NookDir::project_lock).
/// The [`ProjectLock`] is held while the task is read and changed, so that the
/// task is not cleaned meanwhile.
///
/// # Errors
///
/// Fails if the project lock cannot be taken, if there is no such task, if it does not
/// need review, if `shown` is not its last run, if it has no recorded commit, if an
/// approval finds the branch gone or moved, if the reason of a rejection is blank, and if
/// git cannot be run. Also fails as [`EventStore::change_state`] does.
pub fn decide(
    store: &mut EventStore,
    lock: &Path,
    repo: &Path,
    id: TaskId,
    shown: Option<u32>,
    verdict: Verdict,
) -> Result<Task, Error> {
    let _lock = ProjectLock::acquire(lock)?;
    let task = store.task(id)?;
    if task.state != TaskState::NeedsReview {
        return Err(Error::other(format!(
            "task {id} is {}; only a task that needs review can be approved or rejected",
            task.state
        )));
    }
    let events = store.events(id)?;
    let last = current_run(&events);
    if let Some(shown) = shown.filter(|&shown| shown != last) {
        return Err(Error::other(format!(
            "task {id} ran again since you looked at it, so nothing was decided about run {shown}; \
             look at the results of run {last} and decide again"
        )));
    }
    let commit = last_commit(&events)
        .ok_or_else(|| Error::other(format!("task {id} has no recorded commit")))?;
    if matches!(verdict, Verdict::Approved { .. }) {
        ensure_at(repo, id, &task.branch, &commit, "approved")?;
    }
    let decision = Decision {
        by: Decider::User,
        commit,
        verdict,
    };
    store.change_state(id, StateChanged::decided(task.state, decision)?)
}

/// The last commit that was recorded in `events`, which are those of one task.
pub(crate) fn last_commit(events: &[RecordedEvent]) -> Option<String> {
    events
        .iter()
        .rev()
        .find_map(|recorded| match &recorded.event {
            Event::CommitRecorded(recorded) => Some(recorded.commit.clone()),
            _ => None,
        })
}
