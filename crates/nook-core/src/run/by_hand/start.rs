//! A person can commit while the task waits for its slot, is prepared, or waits for an account.
//! What a person started goes on with that. What nook began by itself goes back to where it was.
//! But an agent that is to solve a conflict before the gates goes on: its run has made changes by
//! then, and to go back would hide them.

use std::path::Path;

use nook_protocol::event::{Event, Origin, StateChanged};
use nook_protocol::text::one_line;
use tokio::task::spawn_blocking;

use super::files::{FilesAt, hold};
use super::{ByHand, find};
use crate::Error;
use crate::records::store::EventStore;
use crate::records::task::{Task, TaskId};
use crate::run::by_hand::event::is_known;
use crate::system::error::describe;

/// Records what the branch has besides the recorded commit, because nobody could tell later whose
/// that is. If this fails, the task is where it was before the run.
///
/// For a task that Nook may merge by itself, the files have to be as the last step left them, or a
/// person merges it. `place` is `None` if that step was Nook itself, which made the worktree.
pub(crate) async fn ensure_may_start(
    store: &mut EventStore,
    repo: &Path,
    base: &str,
    id: TaskId,
    place: Option<&FilesAt<'_>>,
) -> Result<(), Error> {
    let (task, history) = (store.task(id)?, store.history(id)?);
    if !task.state.is_active() {
        return Err(Error::other(format!("task {id} is not to start anymore")));
    }
    let gives_way = task.is_begun_by_nook() && !history.solves();
    let stop = { history.stopped.clone() }.filter(|_| gives_way);
    let looked = {
        let (repo, base) = (repo.to_owned(), base.to_owned());
        let branch = task.branch.clone();
        let files = place.and_then(|place| place.files(&task, &history));
        spawn_blocking(move || {
            let found = find(&repo, Some(&base), &branch, &history).map(|found| {
                let is_known = is_known(&found, &history);
                (found, is_known)
            });
            let changed = files.map(|files| {
                // What was found says more of a commit.
                let changed = files.compare().without_commits();
                (files, changed)
            });
            (found, changed)
        })
    };
    let (looked, changed) = looked.await.expect("reading the branch does not panic");
    if let Some(stop) = stop
        && let Some(why) = why_not(looked.as_ref().map(|(found, _)| found.by_hand.as_deref()))
    {
        give_back(store, &task, stop.change, &why)?;
        return Err(Error::other(why));
    }
    let not_looked = looked.as_ref().err().map(|error| Origin::Unseen {
        why: one_line(&describe(error)),
    });
    match looked {
        Ok((_, true)) => {}
        Ok((found, false)) => store.record(id, Event::CommitsFound(found))?,
        Err(error) => {
            // The agent can work without this look.
            let error = describe(&error);
            tracing::warn!(task = %id, error, "could not look for new commits");
        }
    }
    hold(store, id, not_looked.into_iter().collect())?;
    changed.map_or(Ok(()), |(files, changed)| files.record(store, changed))
}

/// Only for an agent that nook starts by itself.
pub(crate) fn why_not(looked: Result<Option<&ByHand>, &Error>) -> Option<String> {
    match looked {
        Ok(found) => {
            let found = found.filter(|found| found.after_run)?;
            Some(format!(
                "its branch is not as the run left it: {}",
                found.describe()
            ))
        }
        Err(error) => Some(format!(
            "nobody can tell whether its branch has new commits: {}",
            describe(error)
        )),
    }
}

/// Brings the task back to where `stop` had put it, because of `why`. Its agent has not started.
/// Fails if the user has stopped it meanwhile.
pub(crate) fn give_back(
    store: &mut EventStore,
    task: &Task,
    stop: StateChanged,
    why: &str,
) -> Result<(), Error> {
    tracing::info!(task = %task.id, why, "the task does not start by itself");
    let back = StateChanged {
        from: task.state,
        ..StateChanged::back_to(stop)
    };
    store.give_back(task.id, back).map(drop)
}
