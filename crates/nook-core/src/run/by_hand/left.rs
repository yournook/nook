//! Recording where a step of a run left the branch of its task, before the end of the run is
//! recorded. A person who sees that the task has ended can commit at once, and nobody could tell
//! later that this commit is not from the run.

use std::path::Path;
use std::time::Duration;

use nook_protocol::event::{BranchLeft, Event, ProcessGroupStarted};
use tokio::task::{JoinHandle, spawn_blocking};
use tokio::time::{Instant, timeout, timeout_at};

use crate::Error;
use crate::records::store::EventStore;
use crate::records::task::{Task, TaskId};
use crate::records::task_left::recorded::RecordedLeft;
use crate::repository::branch::resolve_branch;
use crate::run::by_hand::files::{Files, FilesAt, Seen};
use crate::run::recovery::ensure_over;
use crate::system::error::describe;
use crate::system::supervisor::ProcessGroup;

/// The disk of the repository can be away.
const PATIENCE: Duration = Duration::from_secs(10);

/// Those that changed are read, and the task goes on only then.
const PATIENCE_FOR_FILES: Duration = Duration::from_secs(60);

/// If this fails, it is only logged: nobody can tell then who made a commit on the branch.
pub(crate) async fn note(
    store: &mut EventStore,
    repo: &Path,
    id: TaskId,
    place: Option<&FilesAt<'_>>,
) {
    look_within(PATIENCE, store, repo, id, (true, place))
        .record(store)
        .await;
}

/// Whatever a person commits after this began is not from the step, also if the end of the step has
/// to be settled or kept before this is [recorded](Looking::record).
///
/// Only for the end of a step that had no terminal.
pub(crate) fn look(
    store: &EventStore,
    repo: &Path,
    id: TaskId,
    place: Option<&FilesAt<'_>>,
) -> Looking {
    look_within(PATIENCE, store, repo, id, (false, place))
}

/// Like [`look`], but [records](Looking::record) nothing after `limit`.
pub(crate) fn look_within(
    limit: Duration,
    store: &EventStore,
    repo: &Path,
    id: TaskId,
    (had_terminal, place): (bool, Option<&FilesAt<'_>>),
) -> Looking {
    Looking {
        id,
        until: Instant::now() + limit,
        looked: begin(store, repo, id, had_terminal, place),
    }
}

#[derive(Debug)]
#[must_use = "nobody knows where the branch was before this is recorded"]
pub(crate) struct Looking {
    id: TaskId,
    until: Instant,
    looked: Result<Option<Looked>, Error>,
}

#[derive(Debug)]
struct Looked {
    state_event: u64,
    left: JoinHandle<Result<Option<BranchLeft>, Error>>,
    /// For the next start to compare with.
    files: Option<(Files, JoinHandle<Result<Seen, Error>>)>,
}

impl Looking {
    pub(crate) async fn record(self, store: &mut EventStore) {
        let id = self.id;
        if let Err(error) = self.try_record(store).await {
            let error = describe(&error);
            tracing::warn!(task = %id, error, "could not record where the branch is");
        }
    }

    async fn try_record(self, store: &mut EventStore) -> Result<(), Error> {
        let Some(Looked {
            state_event,
            left,
            files,
        }) = self.looked?
        else {
            return Ok(());
        };
        let recorded = Self::try_record_branch(self.id, self.until, store, (state_event, left));
        let recorded = recorded.await;
        if let Some((files, seen)) = files {
            let seen = timeout(PATIENCE_FOR_FILES, seen).await;
            let seen = seen.map_err(|_| {
                let most = PATIENCE_FOR_FILES.as_secs();
                Error::other(format!("reading the files took more than {most} seconds"))
            });
            files.keep(seen.and_then(|seen| seen.expect("reading the files does not panic")));
        }
        recorded
    }

    async fn try_record_branch(
        id: TaskId,
        until: Instant,
        store: &mut EventStore,
        (state_event, left): (u64, JoinHandle<Result<Option<BranchLeft>, Error>>),
    ) -> Result<(), Error> {
        let left = timeout_at(until, left).await;
        let left = left.map_err(|_| Error::other("reading the branch takes too long"))?;
        let left = left.expect("reading the branch does not panic")?;
        left.map_or(Ok(()), |left| record(store, id, state_event, left))
    }
}

fn begin(
    store: &EventStore,
    repo: &Path,
    id: TaskId,
    had_terminal: bool,
    place: Option<&FilesAt<'_>>,
) -> Result<Option<Looked>, Error> {
    let history = store.history(id)?;
    if history.left.is_some() {
        return Ok(None);
    }
    let (task, repo) = (store.task(id)?, repo.to_owned());
    let state_event = task.state_event;
    let files = place.and_then(|place| place.files(&task, &history));
    let files = files.map(|files| {
        let now = files.clone();
        (files, spawn_blocking(move || now.now()))
    });
    // What earlier runs left can have ended since.
    let left_runs = RecordedLeft::of_task(store, id)?;
    let left = tokio::spawn(async move {
        let left_runs = left_runs.may_still_run(&task).await?;
        let looked = spawn_blocking(move || {
            let started = history.process_group.clone();
            // Without a terminal, a step has no session with other groups.
            let is_gone = |started: &ProcessGroupStarted| {
                ProcessGroup::orphan(started.pgid).is_none_or(|group| group.is_gone())
            };
            let is_over = !had_terminal && started.as_ref().is_none_or(is_gone);
            let is_quiet = !left_runs && (is_over || ensure_over(&task, started).is_ok());
            now(&repo, &task, is_quiet)
        });
        looked.await.expect("reading the branch does not panic")
    });
    Ok(Some(Looked {
        state_event,
        left,
        files,
    }))
}

/// `None` if the run made no branch.
pub(crate) fn now(repo: &Path, task: &Task, is_quiet: bool) -> Result<Option<BranchLeft>, Error> {
    match resolve_branch(repo, &task.branch) {
        Err(Error::BranchNotFound { .. }) => Ok(None),
        resolved => resolved.map(|commit| Some(BranchLeft { commit, is_quiet })),
    }
}

/// Records nothing if the state of the task has changed since `state_event`.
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
