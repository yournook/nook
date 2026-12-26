//! Starting the tasks that Nook starts by itself, once each is due.
//!
//! [`Task::next_start`] says when and why, from the events of the task alone. So nothing has to
//! be remembered over a restart, and a start that was cut short is simply done again. This looks
//! for the tasks that are due, and sleeps until the next one is.
//!
//! None starts in a stopped project. Why a start did not come about is recorded, because the user
//! has to know it. It is tried again after a while, at most [`FOLLOW_INTERVAL`]: no error says for
//! sure that it stays, and a `nook.toml` that is being edited must not end the retries of a task.

use std::collections::HashSet;
use std::time::{Duration, SystemTime};

use tokio::task::{JoinSet, spawn_blocking};
use tokio::time::timeout;

use super::resume::go_on;
use super::run_again::{Again, GoesOn, Runs};
use super::{FOLLOW_INTERVAL, Scheduler};
use crate::Error;
use crate::account::Accounts;
use crate::config::{Config, PROMPT};
use crate::error::describe;
use crate::event::Retry;
use crate::next_start::{NextStart, StartReason};
use crate::project::{ProjectName, Registry};
use crate::resume::can_never_go_on;
use crate::task::history::History;
use crate::task::{Task, TaskId};
use crate::transition::Trigger;

/// A task that is to start by itself.
type Planned = (ProjectName, TaskId, NextStart);

impl Scheduler {
    /// Starts every task that is to start by itself, when it is due. Never returns.
    pub(crate) async fn start_planned_tasks(self) {
        let mut starting = HashSet::new();
        let mut starts = JoinSet::new();
        loop {
            while let Some(started) = starts.try_join_next() {
                // One that panicked stays, so that it is not tried without end. The panic is
                // already reported by the panic hook.
                if let Ok(key) = started {
                    starting.remove(&key);
                }
            }
            let this = self.clone();
            let planned = spawn_blocking(move || this.planned_starts()).await;
            let (due, wait) = sort_out(planned.unwrap_or_default(), SystemTime::now());
            for (project, id, planned) in due {
                let key = (project.clone(), id, planned.at);
                if starting.insert(key.clone()) {
                    let this = self.clone();
                    // Each on its own, because it can wait for the lock of its project.
                    starts.spawn_blocking(move || {
                        this.start_planned(&project, id, planned);
                        key
                    });
                }
            }
            let _ = timeout(wait, self.0.to_start.notified()).await;
        }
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
            if !self.0.nook.database(&project.name).exists() {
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

    fn planned_starts_of(&self, project: &ProjectName) -> Result<Vec<Planned>, Error> {
        let store = self.open_store(project)?;
        if store.stop()?.is_some() {
            // Its start wakes the one that asks.
            return Ok(Vec::new());
        }
        let tasks = store.tasks()?;
        let planned = |task: &Task| Some((project.clone(), task.id, task.planned_start()?));
        Ok(tasks.iter().filter_map(planned).collect())
    }

    /// Starts the task `id`, or lets it wait for a slot, unless it is not to start as `planned`
    /// anymore. Records why if it cannot start.
    pub(super) fn start_planned(&self, project: &ProjectName, id: TaskId, planned: NextStart) {
        let started = self.run_again(project, id, |task, history, _, config| {
            if task.planned_start() != Some(planned) {
                return Err(Error::other(
                    "something else happened to the task meanwhile",
                ));
            }
            match planned.why {
                StartReason::AutoRetry => auto_retry(task, history, self.accounts(), config),
            }
        });
        let Err(error) = started else {
            return;
        };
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
        let recorded = self
            .open_store(project)
            .and_then(|mut store| store.record_start_failed(id, planned, detail));
        if let Err(error) = recorded {
            tracing::error!(
                project = project.as_str(),
                task = %id,
                error = describe(&error),
                "could not record why the task did not start"
            );
        }
    }

    /// Whether `error` is nothing to record for the task: its store does not work, or its project
    /// or this daemon is gone.
    pub(super) fn is_not_about_task(&self, error: &Error) -> bool {
        let is_known = matches!(
            error,
            Error::EventStore { .. } | Error::ProjectNotFound { .. }
        );
        is_known || self.running().is_none()
    }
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

/// The automatic retry of `task`: in its last conversation if that can go on, and otherwise in a
/// new one of the same agent. The user is not there, so it never talks to them.
///
/// # Errors
///
/// Fails, among other things, if nobody can say now whether the conversation can go on. A new one
/// would give it up for good.
fn auto_retry(
    task: &Task,
    history: &History,
    accounts: &Accounts,
    config: &Config,
) -> Result<Again, Error> {
    let resumed = go_on(task, history, accounts, config, None, false)?;
    let goes_on = resumed.as_ref().map_or(GoesOn::No, |_| GoesOn::Yes);
    let retry = match resumed {
        Ok(retry) => retry,
        // Its record cannot be read now.
        Err(error) if !can_never_go_on(history, accounts, config, false) => return Err(error),
        Err(_) => Retry {
            prompt: None,
            agent: config.agent(history.agent())?.name.clone(),
            interactive: false,
            fix: Vec::new(),
        },
    };
    // Until now, the agent may have run only with its `interactive_args`.
    let agent = config.agent(Some(&retry.agent))?;
    if history.was_created_to_talk() && !agent.args.iter().any(|arg| arg.contains(PROMPT)) {
        return Err(Error::other(format!(
            "the agent {:?} does not get a prompt when it works alone: add \"{{prompt}}\" to its \
             `args` in {}",
            agent.name, agent.file
        )));
    }
    // What the user wrote before is no prompt of this run. The agent gets it with the rest.
    let retry = Retry {
        prompt: None,
        ..retry
    };
    let triggers = (Trigger::AutoRetry, Trigger::AutoRetryAtLimit);
    Ok(Again {
        reason: "nook retried the task by itself".to_owned(),
        runs: Runs::Agent(retry, triggers, goes_on),
    })
}

#[cfg(test)]
mod tests;
