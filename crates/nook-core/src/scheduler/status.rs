//! What the tasks of a project are and do now.

use std::collections::BTreeMap;

use tokio::task::spawn_blocking;

use super::Scheduler;
use crate::Error;
use crate::activity::Activity;
#[cfg(doc)]
use crate::project::ProjectError;
use crate::project::{ProjectName, Registry};
use crate::status::{self, TaskDetails, TaskReport, UnfinishedState};
use crate::store::EventStore;
#[cfg(doc)]
use crate::task::TaskError;
use crate::task::{Task, TaskId};
use crate::task_run::with_store;

impl Scheduler {
    /// The current state of every task of `project`, ordered by ID, and what its agent or
    /// its gate does.
    ///
    /// # Errors
    ///
    /// Returns [`ProjectError::ProjectNotFound`] if there is no such project, and the
    /// errors of reading the event store.
    ///
    /// # Panics
    ///
    /// Panics if reading the event store panics.
    pub async fn tasks(&self, project: &ProjectName) -> Result<Vec<TaskReport>, Error> {
        Registry::load(&self.0.nook)?.find_by_name(project)?;
        let tasks = with_store(&self.0.nook, project, EventStore::tasks).await?;
        let activities = self.activities(project).await;
        let report = |task: Task| {
            let check_runs = task.running_check.is_some();
            let mut report = TaskReport::from(task);
            report.tell(activities.get(&report.id).copied(), check_runs);
            report
        };
        Ok(tasks.into_iter().map(report).collect())
    }

    /// What the agent or the gate of every task of `project` that is active does now, for
    /// [`TaskReport::tell`].
    pub(crate) async fn activities(&self, project: &ProjectName) -> BTreeMap<TaskId, Activity> {
        let watches: Vec<_> = match self.running().as_ref() {
            Some(running) => { running.controls.iter() }
                .filter(|((name, _), _)| name == project)
                .map(|((_, id), controls)| (*id, controls.terminal.watch.clone()))
                .collect(),
            None => Vec::new(),
        };
        spawn_blocking(move || {
            let activities = watches.into_iter();
            let activities = activities.map(|(id, watch)| watch.activity().map(|now| (id, now)));
            activities.flatten().collect()
        })
        .await
        .expect("looking at the logs does not panic")
    }

    /// Whether a task of `project` is active, so that its activity can change.
    pub(crate) fn runs_a_task(&self, project: &ProjectName) -> bool {
        let running = self.running();
        let mut controls = running.iter().flat_map(|running| running.controls.keys());
        controls.any(|(name, _)| name == project)
    }

    /// Everything that was recorded about the result of a task so far, and what its agent
    /// or its gate does.
    ///
    /// # Errors
    ///
    /// Returns [`ProjectError::ProjectNotFound`] and [`TaskError::TaskNotFound`] if there
    /// is no such project or task, and the errors of reading the event store.
    ///
    /// # Panics
    ///
    /// Panics if reading the event store panics.
    pub async fn task_details(
        &self,
        project: &ProjectName,
        id: TaskId,
    ) -> Result<TaskDetails, Error> {
        Registry::load(&self.0.nook)?.find_by_name(project)?;
        let logs = self.0.nook.task_logs(project, id);
        let mut details = with_store(&self.0.nook, project, move |store| {
            status::details(store, &logs, id)
        })
        .await?;
        let activity = self.activities(project).await.get(&id).copied();
        let mut checks = details.unfinished_checks.iter();
        let check_runs = checks.any(|check| check.state == UnfinishedState::Running);
        details.task.tell(activity, check_runs);
        Ok(details)
    }
}
