//! Pushing the tasks that pass, and opening their pull requests, without being asked.
//!
//! What is to be pushed is derived from the event store each time: a Passed task whose
//! checked commit is in no pull request, see
//! [`is_left_to_nook`](crate::pull_request::is_left_to_nook). Nothing has to be remembered
//! over a restart, and a push that was cut short is simply done again.
//!
//! A task is pushed only if its last run was started with that setting on and it still
//! is. Turning it on therefore pushes no task that passed before.
//!
//! A push that fails is recorded and not tried again, because most reasons need the user.

use std::thread;

use tokio::task::{JoinSet, spawn_blocking};
use tokio::time::timeout;

use super::{FOLLOW_INTERVAL, Pushing, STORE_RETRY, Scheduler};
use crate::Error;
use crate::config::load_project;
use crate::error::describe;
use crate::event::{Event, PushFailed, RecordedEvent};
use crate::project::{ProjectName, Registry};
use crate::pull_request::{is_left_to_nook, lacks_commit};
use crate::task::TaskId;

impl Scheduler {
    /// Pushes every task that passes. Never returns.
    pub(crate) async fn push_passed_tasks(self) {
        let mut pushes = JoinSet::new();
        loop {
            let this = self.clone();
            // A panic is already reported by the panic hook.
            let found = spawn_blocking(move || this.tasks_to_push()).await;
            for (project, id) in found.unwrap_or_default() {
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
            if !self.0.nook.database(&project.name).exists() {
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
        let store = self.open_store(project)?;
        let mut found = Vec::new();
        for task in store.tasks()?.iter().filter(|task| lacks_commit(task)) {
            let events = store.events(task.id)?;
            if is_left_to_nook(task, &events) && ran_with_auto(&events) {
                found.push(task.id);
            }
        }
        // Settings that cannot be read fail the push, which tells the user.
        if !found.is_empty()
            && let Ok((_, loaded)) = load_project(&self.0.nook, project)
            && !loaded.config.auto_pull_request
        {
            found.clear();
        }
        Ok(found)
    }

    /// Pushes the task `id`, unless that is done or going on, and records why if it fails.
    fn push_unasked(&self, project: &ProjectName, id: TaskId) {
        let Ok(_pushing) = Pushing::new(self, project, id) else {
            return;
        };
        if let Err(error) = self.try_push_unasked(project, id) {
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

    fn try_push_unasked(&self, project: &ProjectName, id: TaskId) -> Result<(), Error> {
        let mut store = self.open_store(project)?;
        // Another push may have ended since the task was found.
        let task = store.task(id)?;
        let events = store.events(id)?;
        let is_left = is_left_to_nook(&task, &events);
        let Some(commit) = task.commit.clone().filter(|_| is_left) else {
            return Ok(());
        };
        let pushed = self.with_push(project, id, |push, store, details| {
            push.open_unasked(store, details)
        });
        let Err(error) = pushed else {
            self.0.pushed.notify_one();
            return Ok(());
        };
        let detail = describe(&error);
        tracing::warn!(
            project = project.as_str(),
            task = %id,
            error = detail,
            "could not bring the task into a pull request"
        );
        store.record_push_failed(id, PushFailed { commit, detail })
    }
}

/// Whether the last run of a task with these `events` was to be pushed if it passed.
fn ran_with_auto(events: &[RecordedEvent]) -> bool {
    let last = events
        .iter()
        .rev()
        .find_map(|recorded| match &recorded.event {
            Event::ConfigRecorded(config) => Some(config.auto_pull_request),
            _ => None,
        });
    last.unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::ran_with_auto;

    /// Otherwise the first daemon after an update would push every old task.
    #[test]
    fn a_task_that_ran_before_the_setting_existed_is_not_pushed() {
        let recorded = |seq: u64, auto: Option<bool>| {
            let mut data = json!({
                "config_commit": "c0f1",
                "max_parallel": 1,
                "agents": [],
                "gates": [],
                "worktree": {
                    "base": null, "setup": null, "setup_timeout_ms": 1, "copy": [], "shared": [],
                },
                "env": [],
            });
            if let Some(auto) = auto {
                data["auto_pull_request"] = auto.into();
            }
            let event = json!({
                "seq": seq, "task": 1, "recorded_at_ms": 0, "kind": "config_recorded", "data": data,
            });
            serde_json::from_value(event).unwrap()
        };

        assert!(!ran_with_auto(&[]));
        assert!(!ran_with_auto(&[recorded(1, None)]));
        // The last run counts.
        assert!(ran_with_auto(&[recorded(1, None), recorded(2, Some(true))]));
        assert!(!ran_with_auto(&[
            recorded(1, Some(true)),
            recorded(2, Some(false))
        ]));
    }
}
