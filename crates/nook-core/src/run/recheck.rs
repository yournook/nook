//! A recheck runs the checks again on the commit that an earlier run verified, without the agent.
//! It never takes the state of the worktree for the truth: it only finds out whether the worktree
//! still holds the commit.
//!
//! If it gives gates more time, only they run again. The new limits apply to the later runs of the
//! task too, and never to another task.

use nook_protocol::event::{CheckOutcome, DiffSummary};
use nook_protocol::limit::GateLimit;

use crate::Error;
use crate::records::task::history::History;
use crate::records::task::{Task, TaskId, TaskState};
use crate::run::by_hand::ByHand;

/// If this fails, the commit of an earlier run does not count, because the agent may have changed
/// the worktree since.
pub(crate) fn verified(id: TaskId, history: &History) -> Result<(&str, &DiffSummary), Error> {
    let found = &history.found;
    { found.commit.as_deref() }
        .zip(found.diff.as_ref())
        .ok_or_else(|| Error::other(format!("task {id} has no recorded commit")))
}

/// The commit that the run takes over, or else the [`verified`] one.
pub(crate) fn to_check(id: TaskId, history: &History) -> Result<&str, Error> {
    match &history.taken {
        Some(taken) => Ok(&taken.commit),
        None => verified(id, history).map(|(commit, _)| commit),
    }
}

/// Fails only if nook `found` that the commit of the branch is not the recorded one.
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

/// The gates may run on the recorded commit, or on what nook found on the branch instead.
pub(crate) fn ensure_checkable(
    task: &Task,
    history: &History,
    more_time: &[GateLimit],
) -> Result<(), Error> {
    let id = task.id;
    if task.by_hand.is_none() {
        ensure_recheckable(task, history)?;
        return ensure_more_time_fits(task, history, more_time);
    }
    // A recheck does not make the worktree ready.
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

/// More time is only for gates that did not finish in the last run, each named once, with a limit
/// that a `nook.toml` could have.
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

/// No recheck after a rejection by a person.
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
