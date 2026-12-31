//! Pushing the tasks that pass, and opening their pull requests, without being asked.
//!
//! What is to be pushed is derived from the event store each time: a Passed task whose
//! checked commit is in no pull request, see
//! [`is_left_to_nook`](crate::records::pull_request::is_left_to_nook). Nothing has to be remembered
//! over a restart, and a push that was cut short is simply done again.
//!
//! A task is pushed only if its last run was started with that setting on and it still
//! is. Turning it on therefore pushes no task that passed before.
//!
//! A push that fails is recorded. If only the connection failed, it is done again once GitHub
//! answers, see `follow.rs`, which asks also if it has nothing else to ask. After each failure in a
//! row, more time has to pass. Any other reason needs the user, so nothing is tried again.
//!
//! A task that started from the changes of others waits for their merge. If they were merged
//! with a squash or a rebase, its branch is brought up to date first, see [`crate::run::earlier`].
//! That is another run, and the end of it comes back here.

use std::thread;
use std::time::{Duration, SystemTime};

use nook_protocol::event::{Event, PushFailed, RecordedEvent};
use tokio::task::{JoinSet, spawn_blocking};
use tokio::time::timeout;

use super::{FOLLOW_INTERVAL, Pushing, STORE_RETRY, Scheduler};
use crate::Error;
use crate::records::config::load_project;
use crate::records::pull_request::{is_left_to_nook, lacks_commit};
use crate::records::task::TaskId;
use crate::repository::project::{ProjectName, Registry};
use crate::system::error::describe;

/// Why Nook updates a task that it is about to push.
const AFTER_MERGE: &str = "its pull request would show changes that were merged already";

/// The longest time from a push without a connection to the next one.
const LONGEST_WAIT: Duration = Duration::from_hours(1);

/// How far Nook got with a task that it pushes without being asked.
enum Push {
    Over,
    /// A person had its commit merged already.
    Merged,
    /// Its pull request is in the merge queue, and GitHub would merge it without the new commit.
    Waits,
    /// Its branch has to be brought up to date first.
    NeedsUpdate {
        commit: String,
    },
}

impl Scheduler {
    /// Pushes every task that passes. Never returns.
    pub(crate) async fn push_passed_tasks(self) {
        let mut pushes = JoinSet::new();
        loop {
            let this = self.clone();
            // A panic is already reported by the panic hook.
            let to_push = spawn_blocking(move || this.tasks_to_push()).await;
            for (project, id) in to_push.unwrap_or_default() {
                let this = self.clone();
                // Each on its own, because a hook can make one push take long.
                pushes.spawn_blocking(move || this.push_unasked(&project, id));
            }
            while pushes.try_join_next().is_some() {}
            // Looks again after a while in case a store could not be read.
            let _ = timeout(FOLLOW_INTERVAL, self.0.to_push.notified()).await;
        }
    }

    fn tasks_to_push(&self) -> Vec<(ProjectName, TaskId)> {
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
            match self.tasks_to_push_of(&project.name) {
                Ok(tasks) => found.extend(tasks.into_iter().map(|id| (project.name.clone(), id))),
                Err(error) => tracing::error!(
                    project = project.name.as_str(),
                    error = describe(&error),
                    "could not find the tasks to push"
                ),
            }
        }
        found
    }

    /// The tasks of `project` that Nook has yet to push without being asked.
    pub(super) fn tasks_to_push_of(&self, project: &ProjectName) -> Result<Vec<TaskId>, Error> {
        self.left_to_nook(project, false)
    }

    /// Pushes the tasks of `project` again that had no connection, as far as that is due.
    pub(super) fn repeat_pushes(&self, project: &ProjectName) -> Result<(), Error> {
        let store = self.open_store(project)?;
        for id in self.left_to_nook(project, true)? {
            if is_due(&store.events(id)?, SystemTime::now()) {
                let (this, project) = (self.clone(), project.clone());
                spawn_blocking(move || this.push_unasked(&project, id));
            }
        }
        Ok(())
    }

    /// The tasks that Nook pushes: those whose push has failed for want of a connection, or the
    /// others.
    fn left_to_nook(&self, project: &ProjectName, has_failed: bool) -> Result<Vec<TaskId>, Error> {
        let store = self.open_store(project)?;
        let mut tasks = store.tasks()?;
        tasks.retain(|task| lacks_commit(task) && task.push_failed.is_some() == has_failed);
        if tasks.is_empty() {
            // Without starting git for the settings.
            return Ok(Vec::new());
        }
        // First, because without it every task that passed is read again each time, and
        // they add up. Settings that cannot be read fail the push, which tells the user.
        if let Ok((_, loaded)) = load_project(&self.0.nook, project)
            && !loaded.config.auto_pull_request
        {
            return Ok(Vec::new());
        }
        let mut found = Vec::new();
        for task in &tasks {
            let history = store.history(task.id)?;
            if is_left_to_nook(task, &history) && history.ran_with_auto() {
                found.push(task.id);
            }
        }
        Ok(found)
    }

    /// Pushes the task `id`, unless that is done or going on, and records why if it fails.
    pub(super) fn push_unasked(&self, project: &ProjectName, id: TaskId) {
        let Ok(mut pushing) = Pushing::new(self, project, id) else {
            return;
        };
        let pushed = match self.try_push_unasked(project, id) {
            Ok(Push::Over) => Ok(()),
            Ok(Push::Merged) => {
                // Nook may not have heard of the merge yet, and would find the same task again at once.
                // Whoever hears of it comes back here.
                pushing.looks_again = false;
                Ok(())
            }
            Ok(Push::Waits) => {
                pushing.looks_again = false;
                Ok(())
            }
            Ok(Push::NeedsUpdate { commit }) => {
                // If it is held back, the end of a run, a decision, or new room comes back here.
                pushing.looks_again = false;
                drop(pushing);
                self.update_unasked(project, id, commit)
            }
            Err(error) => Err(error),
        };
        if let Err(error) = pushed {
            tracing::error!(
                project = project.as_str(),
                task = %id,
                error = describe(&error),
                "could not record why the task was not pushed"
            );
            // The end of this push starts the next one.
            thread::sleep(STORE_RETRY);
        }
    }

    fn try_push_unasked(&self, project: &ProjectName, id: TaskId) -> Result<Push, Error> {
        let store = self.open_store(project)?;
        // Another push may have ended since the task was found.
        let task = store.task(id)?;
        let is_left = is_left_to_nook(&task, &store.history(id)?);
        let Some(commit) = task.commit.clone().filter(|_| is_left) else {
            return Ok(Push::Over);
        };
        let pushed = self.with_push(project, id, |push, store, details| {
            if push.shows_others(store)? {
                let commit = commit.clone();
                return Ok(Push::NeedsUpdate { commit });
            }
            push.open_unasked(store, details)?;
            self.0.pushed.notify_one();
            Ok(Push::Over)
        });
        match pushed {
            Ok(push) => Ok(push),
            Err(Error::MergedAlready { .. }) => {
                // One that Nook follows already is asked about soon. Both loops would wake each other
                // without a pause as long as the merge cannot be recorded.
                let is_new = !lacks_commit(&self.open_store(project)?.task(id)?);
                if is_new {
                    self.0.pushed.notify_one();
                }
                Ok(Push::Merged)
            }
            // Nook has not heard of that yet. It does within a minute, and looks again from then on.
            Err(Error::InMergeQueue { .. }) => Ok(Push::Waits),
            Err(error) => {
                self.leave_to_user(project, id, commit, &error, false)?;
                Ok(Push::Over)
            }
        }
    }

    /// Brings the branch of the Passed task `id` up to date before it is pushed.
    fn update_unasked(
        &self,
        project: &ProjectName,
        id: TaskId,
        commit: String,
    ) -> Result<(), Error> {
        match self.bring_up_to_date(project, id, AFTER_MERGE, |_, _, again| Ok(again)) {
            Err(Error::HeldBack { hold }) => {
                self.note_refused_update(project, hold);
                Ok(())
            }
            // The start of a stopped project comes back here too.
            Ok(_) | Err(Error::ProjectStopped { .. }) => Ok(()),
            Err(error) => self.leave_to_user(project, id, commit, &error, true),
        }
    }

    /// Records that `error` kept Nook from pushing `commit` of the task `id`.
    fn leave_to_user(
        &self,
        project: &ProjectName,
        id: TaskId,
        commit: String,
        error: &Error,
        in_update: bool,
    ) -> Result<(), Error> {
        let detail = describe(error);
        tracing::warn!(
            project = project.as_str(),
            task = %id,
            error = detail,
            "could not bring the task into a pull request"
        );
        let failed = PushFailed {
            commit,
            detail,
            in_update,
            tries_again: error.is_no_answer() && !in_update,
        };
        self.open_store(project)?.record_push_failed(id, failed)
    }
}

/// Whether a push that had no connection is due again at `now`, by the `events` of its task. It is
/// at first, and then after a minute, and after about twice as long each time.
fn is_due(events: &[RecordedEvent], now: SystemTime) -> bool {
    let since = events.iter().rev().take_while(|recorded| {
        !matches!(
            recorded.event,
            Event::StateChanged(_) | Event::PullRequestRecorded(_)
        )
    });
    let mut failures = since.filter(|recorded| matches!(recorded.event, Event::PushFailed(_)));
    let Some(last) = failures.next() else {
        return false;
    };
    let before = u32::try_from(failures.count()).unwrap_or(u32::MAX);
    let wait = FOLLOW_INTERVAL.saturating_mul(2_u32.saturating_pow(before) - 1);
    let waited = now.duration_since(last.recorded_at);
    waited.is_ok_and(|waited| waited >= wait.min(LONGEST_WAIT))
}

#[cfg(test)]
mod tests;
