//! The clones of other projects that an agent can read: how they are before it starts, and what is
//! different after it has ended.

use std::future::ready;
use std::pin::Pin;
use std::time::Duration;

use tokio::task::spawn_blocking;

use super::{AgentRun, unless_stopped};
use crate::Error;
use crate::error::describe;
use crate::paths::NookDir;
use crate::reach::compare::{self, CloneRead, LIMIT_IF_STOPPED};
use crate::reach::{LIMIT, RepoChanged, ReposGiven};
use crate::store::EventStore;
use crate::supervisor::Supervisor;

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

/// Compares the clones with how they were `before` the agent of `run`, which has ended, and records
/// what a person has to look at. Returns that.
///
/// Whoever stopped the agent wants to know it too, but not to wait long. A stop that comes only now
/// ends the comparison.
///
/// # Errors
///
/// Fails as the `store` does.
pub(super) async fn compare(
    supervisor: &Supervisor,
    store: &mut EventStore,
    run: &AgentRun<'_>,
    before: Vec<CloneRead>,
    mut cancel: Pin<&mut impl Future<Output = ()>>,
) -> Result<Vec<RepoChanged>, Error> {
    if before.is_empty() {
        return Ok(Vec::new());
    }
    let is_stopped = unless_stopped(supervisor, cancel.as_mut(), ready(Ok(()))).await;
    let is_stopped = is_stopped.is_err();
    let limit = if is_stopped { LIMIT_IF_STOPPED } else { LIMIT };
    let compared = compare_within(run, before.clone(), limit);
    let changed = if is_stopped {
        compared.await
    } else {
        let compared = async { Ok(compared.await) };
        { unless_stopped(supervisor, cancel, compared).await }
            .unwrap_or_else(|error| compare::not_compared(before, &describe(&error)))
    };
    store.record_repos_compared(run.task.id, changed.clone())?;
    Ok(changed)
}

async fn compare_within(
    run: &AgentRun<'_>,
    before: Vec<CloneRead>,
    limit: Duration,
) -> Vec<RepoChanged> {
    let nook = NookDir::new(run.hooks.dir());
    let compared = spawn_blocking(move || compare::compare(&nook, before, limit));
    compared.await.expect(NO_PANIC)
}

const NO_PANIC: &str = "looking at a repository does not panic";

#[cfg(test)]
mod tests;
