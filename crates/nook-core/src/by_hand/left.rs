//! Recording where a step of a run left the branch of its task.
//!
//! That is read as soon as the step and what it started are over, and before the end of the run is
//! recorded. A person who sees that the task has ended can commit at once, and nobody could tell
//! later that this commit is not from the run.

use std::path::Path;
use std::time::Duration;

use tokio::task::spawn_blocking;
use tokio::time::timeout;

use crate::Error;
use crate::branch::resolve_branch;
use crate::error::describe;
use crate::event::{BranchLeft, Event};
use crate::left::recorded::RecordedLeft;
use crate::recovery::ensure_over;
use crate::store::EventStore;
use crate::task::{Task, TaskId};

/// How long the end of a run waits for this. The disk of the repository can be away.
const PATIENCE: Duration = Duration::from_secs(10);

/// Records where the branch of the task `id` of the repository `repo` is, unless that is known since
/// the last step. If this fails, it is only logged: nobody can tell then who made a commit.
pub(crate) async fn note(store: &mut EventStore, repo: &Path, id: TaskId) {
    note_within(PATIENCE, store, repo, id).await;
}

pub(crate) async fn note_within(limit: Duration, store: &mut EventStore, repo: &Path, id: TaskId) {
    let noted = timeout(limit, try_note(store, repo, id)).await;
    let noted = noted.unwrap_or_else(|_| Err(Error::other("reading the branch takes too long")));
    if let Err(error) = noted {
        let error = describe(&error);
        tracing::warn!(task = %id, error, "could not record where the branch is");
    }
}

async fn try_note(store: &mut EventStore, repo: &Path, id: TaskId) -> Result<(), Error> {
    let history = store.history(id)?;
    if history.left.is_some() {
        return Ok(());
    }
    let (task, repo) = (store.task(id)?, repo.to_owned());
    let state_event = task.state_event;
    // Those of earlier runs too, which can have ended since.
    let left_runs = RecordedLeft::of_task(store, id)?;
    // In a box, because each of those around it would hold a copy.
    let left_runs = Box::pin(left_runs.may_still_run(&task)).await?;
    let looked = spawn_blocking(move || {
        let is_quiet = !left_runs && ensure_over(&task, history.process_group.clone()).is_ok();
        now(&repo, &task, is_quiet)
    });
    let left = looked.await.expect("reading the branch does not panic")?;
    left.map_or(Ok(()), |left| record(store, id, state_event, left))
}

/// Where the branch of `task` is, or `None` if its run did not get as far as making it.
pub(crate) fn now(repo: &Path, task: &Task, is_quiet: bool) -> Result<Option<BranchLeft>, Error> {
    match resolve_branch(repo, &task.branch) {
        Err(Error::BranchNotFound { .. }) => Ok(None),
        resolved => resolved.map(|commit| Some(BranchLeft { commit, is_quiet })),
    }
}

/// Records where a run `left` the branch of the task `id`, unless its state has changed since
/// `state_event`.
pub(crate) fn record(
    store: &mut EventStore,
    id: TaskId,
    state_event: u64,
    left: BranchLeft,
) -> Result<(), Error> {
    store.record_if(id, vec![Event::BranchLeft(left)], |now| {
        now.state_event == state_event
    })
}
