//! Recording where a step of a run left the branch of its task.
//!
//! That is read as soon as the step and what it started are over, and before the end of the run is
//! recorded. A person who sees that the task has ended can commit at once, and nobody could tell
//! later that this commit is not from the run.

use std::path::Path;
use std::time::Duration;

use nook_protocol::event::{BranchLeft, Event, ProcessGroupStarted};
use tokio::task::{JoinHandle, spawn_blocking};
use tokio::time::{Instant, timeout_at};

use crate::Error;
use crate::records::store::EventStore;
use crate::records::task::{Task, TaskId};
use crate::records::task_left::recorded::RecordedLeft;
use crate::repository::branch::resolve_branch;
use crate::run::recovery::ensure_over;
use crate::system::error::describe;
use crate::system::supervisor::ProcessGroup;

/// How long the end of a run waits for this. The disk of the repository can be away.
const PATIENCE: Duration = Duration::from_secs(10);

/// Records where the branch of the task `id` of the repository `repo` is, unless that is known since
/// the last step. If this fails, it is only logged: nobody can tell then who made a commit.
pub(crate) async fn note(store: &mut EventStore, repo: &Path, id: TaskId) {
    look_within(PATIENCE, store, repo, id, true)
        .record(store)
        .await;
}

/// Begins to read where the branch of the task `id` of the repository `repo` is, unless that is known
/// since the last step. Whatever a person commits after that is not from the step, also if the end of
/// the step has to be settled or kept before this is [recorded](Looking::record).
///
/// This is for the end of a step that had no terminal.
pub(crate) fn look(store: &EventStore, repo: &Path, id: TaskId) -> Looking {
    look_within(PATIENCE, store, repo, id, false)
}

/// Does what [`look`] says, but [records](Looking::record) nothing after `limit`. `had_terminal` is
/// whether the last step can have been on a terminal.
pub(crate) fn look_within(
    limit: Duration,
    store: &EventStore,
    repo: &Path,
    id: TaskId,
    had_terminal: bool,
) -> Looking {
    Looking {
        id,
        until: Instant::now() + limit,
        looked: begin(store, repo, id, had_terminal),
    }
}

/// A look at the branch of a task that has [begun](look).
#[derive(Debug)]
#[must_use = "nobody knows where the branch was before this is recorded"]
pub(crate) struct Looking {
    id: TaskId,
    until: Instant,
    looked: Result<Option<Looked>, Error>,
}

#[derive(Debug)]
struct Looked {
    /// The last change of the state of the task before the look.
    state_event: u64,
    left: JoinHandle<Result<Option<BranchLeft>, Error>>,
}

impl Looking {
    /// Records what it found, once that is known.
    pub(crate) async fn record(self, store: &mut EventStore) {
        let id = self.id;
        if let Err(error) = self.try_record(store).await {
            let error = describe(&error);
            tracing::warn!(task = %id, error, "could not record where the branch is");
        }
    }

    async fn try_record(self, store: &mut EventStore) -> Result<(), Error> {
        let Some(Looked { state_event, left }) = self.looked? else {
            return Ok(());
        };
        let left = timeout_at(self.until, left).await;
        let left = left.map_err(|_| Error::other("reading the branch takes too long"))?;
        let left = left.expect("reading the branch does not panic")?;
        left.map_or(Ok(()), |left| record(store, self.id, state_event, left))
    }
}

fn begin(
    store: &EventStore,
    repo: &Path,
    id: TaskId,
    had_terminal: bool,
) -> Result<Option<Looked>, Error> {
    let history = store.history(id)?;
    if history.left.is_some() {
        return Ok(None);
    }
    let (task, repo) = (store.task(id)?, repo.to_owned());
    let state_event = task.state_event;
    // Those of earlier runs too, which can have ended since.
    let left_runs = RecordedLeft::of_task(store, id)?;
    let left = tokio::spawn(async move {
        let left_runs = left_runs.may_still_run(&task).await?;
        let looked = spawn_blocking(move || {
            let started = history.process_group.clone();
            // Without a terminal, a step has no session with other groups, for which all processes
            // would have to be listed.
            let is_gone = |started: &ProcessGroupStarted| {
                ProcessGroup::orphan(started.pgid).is_none_or(|group| group.is_gone())
            };
            let is_over = !had_terminal && started.as_ref().is_none_or(is_gone);
            let is_quiet = !left_runs && (is_over || ensure_over(&task, started).is_ok());
            now(&repo, &task, is_quiet)
        });
        looked.await.expect("reading the branch does not panic")
    });
    Ok(Some(Looked { state_event, left }))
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
