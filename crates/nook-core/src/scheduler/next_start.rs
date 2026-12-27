//! Starting the tasks that Nook starts by itself, once each is due.
//!
//! [`Task::next_start`] says when and why, from the events of the task alone. So nothing has to
//! be remembered over a restart, and a start that was cut short is simply done again. This looks
//! for the tasks that are due, and sleeps until the next one is.
//!
//! None starts in a stopped project, and no automatic retry while those of the project are
//! [stopped](crate::retry_stop). Why a start did not come about is recorded, because the user
//! has to know it. It is tried again after a while, at most [`FOLLOW_INTERVAL`]: no error says for
//! sure that it stays, and a `nook.toml` that is being edited must not end the retries of a task.
//!
//! A task that [a rule](crate::pull_request::closing) is about to drop does not start either, nor
//! one of which this daemon has not heard yet whether a rule drops it. If no rule asks for that, the
//! next look finds the task still due.
//!
//! The due tasks of a project start one after the other, so nothing here waits for a single one of
//! them. The last run of one can hang, for example on a disk that does not answer.

use std::cell::Cell;
use std::cmp::Reverse;
use std::collections::HashMap;
use std::future::pending;
use std::time::{Duration, SystemTime};

use tokio::task::{JoinSet, spawn_blocking};
use tokio::time::sleep;

use super::resume::go_on;
use super::run_again::{Again, GoesOn, Runs};
use super::{FOLLOW_INTERVAL, Scheduler};
use crate::Error;
use crate::account::Accounts;
use crate::config::{Agent, Config, PROMPT};
use crate::error::describe;
use crate::event::Retry;
use crate::next_start::{NextStart, StartReason};
use crate::project::{ProjectName, Registry};
use crate::resume::why_never;
use crate::task::history::History;
use crate::task::{Task, TaskId};
use crate::transition::Trigger;

/// A task that is to start by itself.
type Planned = (ProjectName, TaskId, NextStart);

impl Scheduler {
    /// Starts every task that is to start by itself, when it is due. Never returns.
    ///
    /// `clock` says what time it is. It is asked again at least every [`FOLLOW_INTERVAL`], so a
    /// start that was due while the machine slept comes soon after it wakes.
    pub(crate) async fn start_planned_tasks(self, clock: impl Fn() -> SystemTime) {
        let mut starting = HashMap::new();
        let mut starts = JoinSet::new();
        loop {
            let this = self.clone();
            let planned = spawn_blocking(move || this.planned_starts()).await;
            let now = clock();
            let (mut due, wait) = sort_out(planned.unwrap_or_default(), now);
            leave_out(&mut starting, &mut due);
            // Each project on its own, because a start can wait for the lock of its project.
            for due in due.chunk_by(|one, next| one.0 == next.0) {
                starts.spawn(self.clone().start_in_order(due.to_vec(), now));
            }
            tokio::select! {
                () = until_due_again(&mut starting, &mut starts) => {}
                () = self.0.to_start.notified() => {}
                () = sleep(wait) => {}
            }
        }
    }

    /// Starts the tasks of one project that are `due` at `now`, one after the other. Side by side,
    /// any of them could take the last free slot. One that cannot start now does not keep the
    /// others from it. Returns those that can be tried again.
    async fn start_in_order(self, due: Vec<Planned>, now: SystemTime) -> Vec<Planned> {
        let mut tried = Vec::new();
        for start in due {
            let (this, (project, id, planned)) = (self.clone(), start.clone());
            let started = spawn_blocking(move || this.start_planned(&project, id, planned, now));
            // One that panicked is not among them, so that it is not tried without end. The panic
            // is already reported by the panic hook.
            if started.await.is_ok() {
                tried.push(start);
            }
        }
        tried
    }

    /// The tasks of all projects that are to start by themselves, now or later.
    fn planned_starts(&self) -> Vec<Planned> {
        let registry = match Registry::load(&self.0.nook) {
            Ok(registry) => registry,
            Err(error) => {
                tracing::error!(error = describe(&error), "could not read the projects");
                return Vec::new();
            }
        };
        let mut found = Vec::new();
        for project in registry.projects() {
            if self.look_for_database(&project.name) != Some(true) {
                continue;
            }
            match self.planned_starts_of(&project.name) {
                Ok(planned) => found.extend(planned),
                Err(error) => tracing::error!(
                    project = project.name.as_str(),
                    error = describe(&error),
                    "could not find the tasks to start"
                ),
            }
        }
        found
    }

    /// Those of `project`, in the order in which they get the free slots if all of them are due.
    fn planned_starts_of(&self, project: &ProjectName) -> Result<Vec<Planned>, Error> {
        let store = self.open_store(project)?;
        if store.stop()?.is_some() {
            // Its start wakes the one that asks.
            return Ok(Vec::new());
        }
        // So does the person who allows them again.
        let has_retries = store.retry_stop()?.is_none();
        let tasks = store.tasks()?;
        let mut planned: Vec<_> = { tasks.iter() }
            .filter_map(|task| Some((task, task.planned_start()?)))
            .filter(|(_, start)| has_retries || start.why != StartReason::AutoRetry)
            .collect();
        planned
            .sort_by_key(|(task, start)| (Reverse(task.effective_priority()), start.at, task.id));
        let planned = planned.into_iter();
        Ok(planned
            .map(|(task, start)| (project.clone(), task.id, start))
            .collect())
    }

    /// Starts the task `id`, or lets it wait for a slot, unless it is not to start as `planned`
    /// anymore. It is due at `now`. Records why if it cannot start.
    pub(super) fn start_planned(
        &self,
        project: &ProjectName,
        id: TaskId,
        planned: NextStart,
        now: SystemTime,
    ) {
        match self.is_to_be_dropped(project, id) {
            Ok(false) => {}
            Ok(true) => {
                tracing::debug!(task = %id, "a rule may drop the task, so it does not start");
                return;
            }
            Err(error) => {
                // The next look asks again. Without the store, nothing could be recorded either.
                let error = describe(&error);
                tracing::warn!(task = %id, error, "could not tell whether a rule drops the task");
                return;
            }
        }
        let rule_comes_first = Cell::new(false);
        let started = self.run_again_if_over(project, id, |task, history, _, config| {
            // Again, because this can have waited for the project lock for minutes.
            rule_comes_first.set(self.is_to_be_dropped(project, id)?);
            if rule_comes_first.get() {
                return Err(Error::other("a rule may drop the task"));
            }
            if task.planned_start() != Some(planned) {
                return Err(Error::other(
                    "something else happened to the task meanwhile",
                ));
            }
            let accounts = self.accounts();
            match planned.why {
                StartReason::AutoRetry => auto_retry(task, history, accounts, config),
                StartReason::LimitOver => after_limit(task, history, accounts, config),
            }
        });
        let Err(error) = started else {
            return;
        };
        if rule_comes_first.get() {
            // As above, it is nothing that a person has to solve.
            return;
        }
        let detail = describe(&error);
        tracing::warn!(
            project = project.as_str(),
            task = %id,
            error = detail,
            "could not start the task by itself"
        );
        if self.is_not_about_task(&error) {
            return;
        }
        let recorded = self.open_store(project).and_then(|mut store| {
            if matches!(error, Error::RunNotOver { .. }) && has_just_ended(&store.task(id)?, now) {
                return Ok(());
            }
            store.record_start_failed(id, planned, detail)
        });
        if let Err(error) = recorded {
            tracing::error!(
                project = project.as_str(),
                task = %id,
                error = describe(&error),
                "could not record why the task did not start"
            );
        }
    }

    /// Whether `error` is nothing to record for the task: its store does not work, its project or
    /// this daemon is gone, or the automatic retries were stopped meanwhile.
    fn is_not_about_task(&self, error: &Error) -> bool {
        let is_known = matches!(
            error,
            Error::EventStore { .. } | Error::ProjectNotFound { .. } | Error::RetriesStopped { .. }
        );
        is_known || self.running().is_none()
    }
}

/// Leaves out of `due` those that are `starting` already, and adds the others to these. The value
/// of one says whether it was left out since it began: it may be able to start only now.
fn leave_out(starting: &mut HashMap<Planned, bool>, due: &mut Vec<Planned>) {
    due.retain(|start| {
        let is_new = !starting.contains_key(start);
        starting.insert(start.clone(), !is_new);
        is_new
    });
}

/// Takes those whose start is over out of `starting`, until one of them was left out meanwhile.
/// The others are not tried again at once: that would not end if they cannot start.
async fn until_due_again(
    starting: &mut HashMap<Planned, bool>,
    starts: &mut JoinSet<Vec<Planned>>,
) {
    while let Some(started) = starts.join_next().await {
        let started = started.unwrap_or_default();
        let left_out = { started.iter() }.filter(|start| starting.remove(start) == Some(true));
        if left_out.count() > 0 {
            return;
        }
    }
    pending::<()>().await;
}

/// Whether the end of `task` is so new at `now` that its run usually still lets go of the worktree.
/// The next look comes by the time that this is over, so a person hears of a run that hangs.
fn has_just_ended(task: &Task, now: SystemTime) -> bool {
    { now.duration_since(task.state_since) }.is_ok_and(|since| since < FOLLOW_INTERVAL)
}

/// Those of `planned` that are due at `now`, and how long to wait before looking again. That is
/// never long, in case a store could not be read or the clock was set.
fn sort_out(planned: Vec<Planned>, now: SystemTime) -> (Vec<Planned>, Duration) {
    let mut wait = FOLLOW_INTERVAL;
    let mut due = planned;
    due.retain(|(_, _, start)| match start.at.duration_since(now) {
        Ok(left) if !left.is_zero() => {
            wait = wait.min(left);
            false
        }
        _ => true,
    });
    (due, wait)
}

/// The automatic retry of `task`, as [`by_itself`] says.
///
/// # Errors
///
/// Fails as [`by_itself`] does.
fn auto_retry(
    task: &Task,
    history: &History,
    accounts: &Accounts,
    config: &Config,
) -> Result<Again, Error> {
    let (retry, lost) = by_itself(task, history, accounts, config)?;
    let triggers = (Trigger::AutoRetry, Trigger::AutoRetryAtLimit);
    let goes_on = lost.map_or(GoesOn::Yes, |_| GoesOn::No);
    Ok(Again {
        reason: "nook retried the task by itself".to_owned(),
        runs: Runs::Agent(retry, triggers, goes_on),
        rule: None,
    })
}

/// The resume of `task` after a limit of the plan, as [`by_itself`] says.
///
/// # Errors
///
/// Fails as [`by_itself`] does.
fn after_limit(
    task: &Task,
    history: &History,
    accounts: &Accounts,
    config: &Config,
) -> Result<Again, Error> {
    let (retry, lost) = by_itself(task, history, accounts, config)?;
    let triggers = (Trigger::ConditionMet, Trigger::ConditionMetAtLimit);
    let over = "after the usage limit";
    let (goes_on, reason) = match lost {
        None => (
            GoesOn::Yes,
            format!("nook resumed the task by itself {over}"),
        ),
        Some(why) => (
            GoesOn::No,
            format!("nook retried the task by itself in a new conversation {over}, because {why}"),
        ),
    };
    let (runs, rule) = (Runs::Agent(retry, triggers, goes_on), None);
    Ok(Again { reason, runs, rule })
}

/// The run of `task` that Nook starts by itself: in its last conversation if that can go on, and
/// otherwise in a new one of the same agent, with why. The user is not there, so it never talks to
/// them.
///
/// # Errors
///
/// Fails, among other things, if nobody can say now whether the conversation can go on. A new one
/// would give it up for good.
fn by_itself(
    task: &Task,
    history: &History,
    accounts: &Accounts,
    config: &Config,
) -> Result<(Retry, Option<String>), Error> {
    let (retry, lost) = match go_on(task, history, accounts, config, None, false)? {
        Ok(retry) => (retry, None),
        Err(error) => {
            let Some(why) = why_never(history, accounts, config, false) else {
                // Its record cannot be read now.
                return Err(error);
            };
            let anew = Retry {
                prompt: None,
                agent: config.agent(history.agent())?.name.clone(),
                interactive: false,
                fix: Vec::new(),
            };
            (anew, Some(why))
        }
    };
    ensure_works_alone(config.agent(Some(&retry.agent))?, history)?;
    // What the user wrote before is no prompt of this run. The agent gets it with the rest.
    let retry = Retry {
        prompt: None,
        ..retry
    };
    Ok((retry, lost))
}

/// Fails if `agent` would not get a prompt in a run that nobody in front of Nook asked for. Until
/// now, it may have run only with its `interactive_args`.
pub(super) fn ensure_works_alone(agent: &Agent, history: &History) -> Result<(), Error> {
    if history.was_created_to_talk() && !agent.args.iter().any(|arg| arg.contains(PROMPT)) {
        return Err(Error::other(format!(
            "the agent {:?} does not get a prompt when it works alone: add \"{{prompt}}\" to its \
             `args` in {}",
            agent.name, agent.file
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests;
