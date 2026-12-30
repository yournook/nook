//! What a recheck of a task starts from: the commit that an earlier run verified.
//!
//! A recheck runs the checks again on that commit, without the agent. Everything
//! it needs is in the [`History`] of the task, so that a recheck never takes
//! the state of the worktree for the truth: it only finds out whether the
//! worktree still holds the commit.
//!
//! A recheck can give the gates that did not finish more time. Only they run again
//! then, because the others have a result for the commit. The new limits apply to the
//! later runs of the task too, and never to another task.

use nook_protocol::event::{CheckOutcome, DiffSummary};
use nook_protocol::limit::GateLimit;

use crate::Error;
use crate::records::task::history::History;
use crate::records::task::{Task, TaskId, TaskState};
use crate::run::by_hand::ByHand;

/// The commit that a recheck of the task `id` with this `history` runs the checks on, and
/// what the task changed.
///
/// # Errors
///
/// Fails if no commit or no summary of the changes was recorded since the agent last
/// started, which is so if it did not end. The commit of an earlier run does not
/// count then, because the agent may have changed the worktree since.
pub(crate) fn verified(id: TaskId, history: &History) -> Result<(&str, &DiffSummary), Error> {
    let found = &history.found;
    { found.commit.as_deref() }
        .zip(found.diff.as_ref())
        .ok_or_else(|| Error::other(format!("task {id} has no recorded commit")))
}

/// The commit that the checks of the task `id` run on: the one that its run takes over, if it does,
/// or else the [`verified`] one.
///
/// # Errors
///
/// Fails as [`verified`] does.
pub(crate) fn to_check(id: TaskId, history: &History) -> Result<&str, Error> {
    match &history.taken {
        Some(taken) => Ok(&taken.commit),
        None => verified(id, history).map(|(commit, _)| commit),
    }
}

/// Fails unless the person has `seen` the commit at which the branch of the task `id` is, if Nook
/// `found` that it is not the recorded one.
///
/// # Errors
///
/// Fails if they saw another one or none, and says what there is.
pub(crate) fn ensure_seen(
    id: TaskId,
    found: Option<&ByHand>,
    seen: Option<&str>,
) -> Result<(), Error> {
    let there_is = match found {
        Some(found) if seen == Some(&*found.commit) => return Ok(()),
        None if seen.is_none() => return Ok(()),
        Some(found) => found.describe(),
        None => "the commits that you saw are gone".to_owned(),
    };
    Err(Error::other(format!(
        "the branch of task {id} has changed: {there_is}. Look at it, and then recheck the task \
         again"
    )))
}

/// Fails unless the gates of `task` with this `history` may run again: on the recorded commit, with
/// `more_time` for some of them, or on what its branch has instead, if Nook found that.
///
/// # Errors
///
/// Fails if they may not, and says why.
pub(crate) fn ensure_checkable(
    task: &Task,
    history: &History,
    more_time: &[GateLimit],
) -> Result<(), Error> {
    let id = task.id;
    if task.by_hand.is_none() {
        // Otherwise, what the task is was said about other changes.
        ensure_recheckable(task, history)?;
        return ensure_more_time_fits(task, history, more_time);
    }
    // A recheck does not do that, and the gates would fail or pass without it.
    if !history.is_ready() {
        return Err(Error::other(format!(
            "the worktree of task {id} was never ready, so no gate can run in it; retry the task \
             instead, which goes on with the commits"
        )));
    }
    if !more_time.is_empty() {
        return Err(Error::other(format!(
            "no gate of task {id} gets more time, because every gate has to run on the new commits"
        )));
    }
    Ok(())
}

/// Fails unless each of `more_time` is a gate that did not finish in the last run of the
/// `task` with this `history`, and gets a limit that a `nook.toml` could have.
/// It names each gate once.
///
/// # Errors
///
/// Fails if one of them is not such a gate or limit, and says why.
pub(crate) fn ensure_more_time_fits(
    task: &Task,
    history: &History,
    more_time: &[GateLimit],
) -> Result<(), Error> {
    let last_result = |name: &str| {
        let mut of_the_run =
            { history.checks.iter() }.filter(|check| check.run == history.found.run);
        of_the_run.rfind(|check| check.result.name == name)
    };
    for (index, limit) in more_time.iter().enumerate() {
        let refuse = |why: String| {
            Error::other(format!(
                "the gate {:?} of task {} gets no more time: {why}",
                limit.name, task.id
            ))
        };
        if more_time[..index]
            .iter()
            .any(|other| other.name == limit.name)
        {
            return Err(refuse("it is named twice".to_owned()));
        }
        if limit.timeout.is_zero() || limit.timeout > nook_protocol::limit::MAX {
            return Err(refuse("its limit has to be from 1s to 168h".to_owned()));
        }
        let timed_out = last_result(&limit.name)
            .is_some_and(|check| check.result.outcome == CheckOutcome::TimedOut);
        if !timed_out {
            return Err(refuse(
                "it did not run out of time in the last run".to_owned(),
            ));
        }
    }
    Ok(())
}

/// Fails unless the checks of `task` may run again: it needs review, failed, or
/// ended in an error, and its last change of state is not a rejection by a
/// person.
///
/// # Errors
///
/// Fails if the task is in another state, or a person rejected it.
pub(crate) fn ensure_recheckable(task: &Task, history: &History) -> Result<(), Error> {
    if !matches!(
        task.verdict_state(),
        TaskState::NeedsReview | TaskState::Failed | TaskState::Error
    ) {
        return Err(Error::other(format!(
            "task {} {}; only a task that needs review, failed, or ended in an error can be \
             rechecked",
            task.id,
            task.describe_state()
        )));
    }
    if history.rejection().is_some() {
        return Err(Error::other(format!(
            "task {} was rejected by the user, so it is not rechecked",
            task.id
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests;
