//! The clones of other projects that an agent can read: how they are before it starts, and what is
//! different after it has ended.

use std::future::ready;
use std::pin::Pin;
use std::time::Duration;

use tokio::task::spawn_blocking;

use super::{AgentRun, unless_stopped};
use crate::Error;
use crate::error::describe;
use crate::event::ProcessGroupStarted;
use crate::paths::NookDir;
use crate::reach::compare::{self, CloneRead, LIMIT_IF_STOPPED, MAY_STILL_RUN};
use crate::reach::{LIMIT, RepoChanged, ReposGiven};
use crate::step::Ended;
use crate::store::EventStore;
use crate::supervisor::Supervisor;
use crate::task::TaskId;

/// Reads the clones of `repos` for the agent of `run`, which is about to start, and keeps that for
/// the next daemon.
///
/// # Errors
///
/// Fails as the `store` does. What cannot be read is no error: a person decides then.
pub(super) async fn read(
    store: &mut EventStore,
    run: &AgentRun<'_>,
    repos: &ReposGiven,
) -> Result<Vec<CloneRead>, Error> {
    let (nook, given) = (NookDir::new(run.hooks.dir()), repos.given.clone());
    let read = spawn_blocking(move || compare::read(&nook, given, LIMIT));
    let read = read.await.expect(NO_PANIC);
    store.keep_others(run.task.id, &read)?;
    Ok(read)
}

/// Whether a process of an agent that `ended` so may still run, because nobody could stop it.
pub(super) fn may_run(ended: &Result<Ended, Error>) -> bool {
    // Without an end, its command never ran.
    ended.as_ref().is_ok_and(|ended| ended.stopped.is_err())
}

/// Compares the clones with how they were `before` the agent of the task `id`, which has ended, and
/// records what a person has to look at. Returns that. If a process of it `may_run` all the same, it
/// can still change them, so nobody looks at them and they count as not known.
///
/// Whoever stopped the agent wants to know it too, but not to wait long. A stop that comes only now
/// ends the comparison.
///
/// If the daemon stops, its shutdown has taken over the processes of the agent, and this waits for
/// their end. If the daemon is gone before that, nothing is recorded, and the next one compares.
///
/// # Errors
///
/// Fails as the `store` does.
pub(super) async fn compare(
    supervisor: &Supervisor,
    store: &mut EventStore,
    (nook, id): (NookDir, TaskId),
    before: Vec<CloneRead>,
    may_run: bool,
    mut cancel: Pin<&mut impl Future<Output = ()>>,
) -> Result<Vec<RepoChanged>, Error> {
    if before.is_empty() {
        return Ok(Vec::new());
    }
    if !may_run {
        // With what runs beside the agent, such as a gate.
        let groups = store.history(id)?.process_group;
        let leaders = groups.iter().flat_map(ProcessGroupStarted::leaders);
        let leaders: Vec<_> = leaders.map(|leader| leader.pgid).collect();
        supervisor.left_to_shutdown(&leaders).await;
    }
    let is_stopped = unless_stopped(supervisor, cancel.as_mut(), ready(Ok(()))).await;
    let is_stopped = is_stopped.is_err();
    let limit = if is_stopped { LIMIT_IF_STOPPED } else { LIMIT };
    let compared = compare_within(nook, before.clone(), limit);
    let changed = if may_run {
        compare::not_compared(before, MAY_STILL_RUN)
    } else if is_stopped {
        compared.await
    } else {
        let compared = async { Ok(compared.await) };
        { unless_stopped(supervisor, cancel, compared).await }
            .unwrap_or_else(|error| compare::not_compared(before, &describe(&error)))
    };
    store.record_repos_compared(id, changed.clone())?;
    Ok(changed)
}

async fn compare_within(
    nook: NookDir,
    before: Vec<CloneRead>,
    limit: Duration,
) -> Vec<RepoChanged> {
    let compared = spawn_blocking(move || compare::compare(&nook, before, limit));
    compared.await.expect(NO_PANIC)
}

const NO_PANIC: &str = "looking at a repository does not panic";

#[cfg(test)]
mod tests;
