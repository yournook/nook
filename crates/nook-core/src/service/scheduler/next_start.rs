//! [`Task::next_start`] says when and why, from the events of the task alone. So nothing has to be
//! remembered over a restart, and a start that was cut short is done again.
//!
//! Why a start did not come about is recorded, because the user has to know it. It is tried again
//! after at most [`FOLLOW_INTERVAL`]: no error says for sure that it stays, and a `nook.toml` that
//! is being edited must not end the retries of a task.
//!
//! Nothing here waits for a single start, because the last run of a task can hang, for example on a
//! disk that does not answer.

use std::cmp::Reverse;
use std::collections::HashMap;
use std::future::pending;
use std::time::{Duration, SystemTime};

use nook_protocol::event::Retry;
use tokio::task::{JoinSet, spawn_blocking};
use tokio::time::sleep;

use super::resume::go_on;
use super::run_again::{Again, GoesOn, Runs};
use super::{FOLLOW_INTERVAL, Scheduler};
use crate::Error;
use crate::records::config::Config;
use crate::records::next_start::{NextStart, StartReason};
use crate::records::task::history::History;
use crate::records::task::{Task, TaskId};
use crate::records::transition::Trigger;
use crate::repository::project::{ProjectName, Registry};
use crate::run::account::Accounts;
use crate::run::resume::why_never;
use crate::system::error::describe;

type Planned = (ProjectName, TaskId, NextStart);

impl Scheduler {
    /// `clock` is asked at least every [`FOLLOW_INTERVAL`], so a start that was due while the
    /// machine slept comes soon after it wakes.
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

    /// The tasks start one after the other, because side by side any of them could take the last
    /// free slot. Returns those that can be tried again.
    async fn start_in_order(self, due: Vec<Planned>, now: SystemTime) -> Vec<Planned> {
        let mut tried = Vec::new();
        for start in due {
            let (this, (project, id, planned)) = (self.clone(), start.clone());
            let started = spawn_blocking(move || this.start_planned(&project, id, planned, now));
            // A task that panicked is not among them, so that it is not tried without end.
            if started.await.is_ok() {
                tried.push(start);
            }
        }
        tried
    }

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

    /// The tasks are in the order in which they get the free slots if all are due.
    fn planned_starts_of(&self, project: &ProjectName) -> Result<Vec<Planned>, Error> {
        let store = self.open_store(project)?;
        if store.stop()?.is_some() {
            return Ok(Vec::new());
        }
        let tasks = store.tasks()?;
        let mut planned: Vec<_> = { tasks.iter() }
            .filter_map(|task| Some((task, task.planned_start()?)))
            .collect();
        planned
            .sort_by_key(|(task, start)| (Reverse(task.effective_priority()), start.at, task.id));
        let planned = planned.into_iter();
        Ok(planned
            .map(|(task, start)| (project.clone(), task.id, start))
            .collect())
    }

    /// Does nothing if the task is not to start as `planned` anymore. Records why if it cannot
    /// start.
    pub(super) fn start_planned(
        &self,
        project: &ProjectName,
        id: TaskId,
        planned: NextStart,
        now: SystemTime,
    ) {
        // A person who works there would see an agent change their files.
        let is_free = self.0.terminals.ensure_unused(project, id);
        let started = is_free.and_then(|()| {
            self.run_again_if_over(project, id, |task, history, _, config| {
                // New commits in the branch, which were looked for just now, end the plan.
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
            })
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

    /// The store of the task does not work, or its project or this daemon is gone.
    fn is_not_about_task(&self, error: &Error) -> bool {
        let is_known = matches!(
            error,
            Error::EventStore { .. } | Error::ProjectNotFound { .. }
        );
        is_known || self.running().is_none()
    }
}

/// Leaves out of `due` those that are `starting` already. The value of one says whether it was left
/// out since it began: it may be able to start only now.
fn leave_out(starting: &mut HashMap<Planned, bool>, due: &mut Vec<Planned>) {
    due.retain(|start| {
        let is_new = !starting.contains_key(start);
        starting.insert(start.clone(), !is_new);
        is_new
    });
}

/// Returns once the start of a task is over that was left out meanwhile. The others are not tried
/// again at once: that would not end if they cannot start.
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

/// The run of a task usually still lets go of the worktree right after its end. The next look comes
/// by the time that this is over, so a person hears of a run that hangs.
fn has_just_ended(task: &Task, now: SystemTime) -> bool {
    { now.duration_since(task.state_since) }.is_ok_and(|since| since < FOLLOW_INTERVAL)
}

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
    })
}

fn after_limit(
    task: &Task,
    history: &History,
    accounts: &Accounts,
    config: &Config,
) -> Result<Again, Error> {
    let (retry, lost) = by_itself(task, history, accounts, config)?;
    let triggers = (Trigger::ConditionMet, Trigger::ConditionMetAtLimit);
    let (goes_on, reason) = match lost {
        None => (
            GoesOn::Yes,
            "nook resumed the task by itself after the usage limit".to_owned(),
        ),
        Some(why) => (
            GoesOn::No,
            format!(
                "nook retried the task by itself in a new conversation after the usage limit, \
                 because {why}"
            ),
        ),
    };
    Ok(Again {
        reason,
        runs: Runs::Agent(retry, triggers, goes_on),
    })
}

/// The run is in the last conversation of the task if that can go on, and otherwise in a new one of
/// the same agent, with why. It never talks to the user, who is not there.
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
    history.ensure_told_alone(config.agent(Some(&retry.agent))?)?;
    // What the user wrote before is no prompt of this run.
    let retry = Retry {
        prompt: None,
        ..retry
    };
    Ok((retry, lost))
}

#[cfg(test)]
mod tests;
