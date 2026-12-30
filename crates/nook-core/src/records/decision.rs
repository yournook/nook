//! A person approving or rejecting a task that needs review.
//!
//! One decision covers the whole task, with every signal it has. It records who
//! decided, why, and about which commit, so that the commit that was checked is
//! the one that was decided about.

use std::path::Path;

use nook_protocol::event::{Decider, Decision, StateChanged, Verdict};

use crate::Error;
use crate::records::store::EventStore;
use crate::records::task::history::History;
use crate::records::task::{Task, TaskId, TaskState};
use crate::repository::branch::ensure_at;
use crate::system::lock::ProjectLock;

pub(crate) mod event;

/// Records that a person decided `verdict` about task `id`, which moves it to
/// Passed or Failed.
///
/// `shown` is the run whose results the person saw, as in [`Task::runs`], and the
/// decision is refused if it is not the last one. The commit would not tell, because a
/// recheck judges the same one again.
///
/// The decision is about the last commit recorded for the task. An approval
/// also needs the task branch to still point to that commit, so that nothing
/// that was not checked is approved; a rejection does not, because it changes
/// no code. Nothing is merged, and the worktree and the branch stay.
///
/// `repo` is any path inside the repository, and `lock` the lock file of the
/// project, from [`NookDir::project_lock`](crate::system::paths::NookDir::project_lock).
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
    let commit = ensure_decidable(&task, &store.history(id)?)?.to_owned();
    let last = task.runs;
    if let Some(shown) = shown.filter(|&shown| shown != last) {
        return Err(Error::other(format!(
            "task {id} ran again since you looked at it, so nothing was decided about run {shown}; \
             look at the results of run {last} and decide again"
        )));
    }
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

/// The commit that a decision about `task` with this `history` is about.
///
/// # Errors
///
/// Fails if the task does not need review, or if it has no recorded commit.
pub(crate) fn ensure_decidable<'a>(task: &Task, history: &'a History) -> Result<&'a str, Error> {
    let id = task.id;
    if task.state != TaskState::NeedsReview {
        return Err(Error::other(format!(
            "task {id} is {}; only a task that needs review can be approved or rejected",
            task.state
        )));
    }
    { history.found.commit.as_deref() }
        .ok_or_else(|| Error::other(format!("task {id} has no recorded commit")))
}
