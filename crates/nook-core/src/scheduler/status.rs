//! What the tasks of a project are and do now.

use std::collections::BTreeMap;

use super::Scheduler;
use super::disk::Which;
use crate::Error;
use crate::activity::Activity;
use crate::config::{Config, load_project};
use crate::project::{ProjectName, Registry};
use crate::resume;
use crate::status::{self, TaskDetails, TaskReport, UnfinishedState};
use crate::store::EventStore;
use crate::task::{Task, TaskId, TaskState};
use crate::task_dir;

impl Scheduler {
    /// The current state of every task of `project`, ordered by ID, and what its agent or
    /// its gate does.
    ///
    /// # Errors
    ///
    /// Fails if there is no such project or the event store cannot be read.
    pub async fn tasks(&self, project: &ProjectName) -> Result<Vec<TaskReport>, Error> {
        Registry::load(&self.0.nook)?.find_by_name(project)?;
        let mut tasks = self.with_store(project, EventStore::tasks).await?;
        let name = project.clone();
        let tasks = self.blocking(move |this| {
            let reasons = tasks.iter_mut();
            let reasons = reasons.map(|task| (task.id, task.state, &mut task.reason));
            this.tell_why_now(&name, reasons);
            tasks
        });
        let tasks = tasks.await;
        let activities = self.activities(project).await;
        let report = |mut task: Task| {
            task.tell(activities.get(&task.id).copied());
            task.into()
        };
        Ok(tasks.into_iter().map(report).collect())
    }

    /// The [`Config::kind_hints`] of `project`, or none if its settings cannot be read, which
    /// a new task reports. The daemon keeps the settings, so this usually starts no git. A
    /// command would have to start it each time.
    pub(crate) async fn kind_hints(&self, project: &ProjectName) -> Vec<String> {
        let config = self.config_of(project).await;
        config.as_ref().map_or_else(Vec::new, Config::kind_hints)
    }

    /// What the agent or the gate of every task of `project` that is active does now, for
    /// [`Task::tell`].
    pub(crate) async fn activities(&self, project: &ProjectName) -> BTreeMap<TaskId, Activity> {
        let project = project.clone();
        self.blocking(move |this| this.read_activities(&project))
            .await
    }

    /// Like [`Scheduler::activities`], on a thread that may read files.
    pub(super) fn read_activities(&self, project: &ProjectName) -> BTreeMap<TaskId, Activity> {
        let watches: Vec<_> = match self.running().as_ref() {
            Some(running) => { running.controls.iter() }
                .filter(|((name, _), _)| name == project)
                .map(|((_, id), controls)| (*id, controls.terminal.watch.clone()))
                .collect(),
            None => Vec::new(),
        };
        let activities = watches.into_iter();
        let activities = activities.map(|(id, watch)| watch.activity().map(|now| (id, now)));
        activities.flatten().collect()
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
    /// Fails if there is no such project or task, or the event store cannot be read.
    pub async fn task_details(
        &self,
        project: &ProjectName,
        id: TaskId,
    ) -> Result<TaskDetails, Error> {
        Registry::load(&self.0.nook)?.find_by_name(project)?;
        let logs = self.0.nook.task_logs(project, id);
        let (nook, name) = (self.0.nook.clone(), project.clone());
        let accounts = self.0.accounts.clone();
        let read = self.with_store(project, move |store| {
            status::details_and(store, &logs, id, |task, history| {
                let if_resumed = resume::if_resumed(task, history, &accounts, || {
                    load_project(&nook, &name).map(|(_, loaded)| loaded.config)
                });
                (if_resumed, Which::of(task))
            })
        });
        let (mut details, (if_resumed, worktree)) = read.await?;
        details.disk = worktree.and_then(|which| self.disk_use(project, id, which));
        match if_resumed {
            Ok(does) => details.if_resumed = Some(does),
            Err(why) => details.cannot_resume = Some(why),
        }
        let activity = self.activities(project).await.get(&id).copied();
        let mut checks = details.unfinished_checks.iter();
        let check_runs = checks.any(|check| check.state == UnfinishedState::Running);
        let runs = details.task.state == TaskState::Running || check_runs;
        details.task.activity = activity.filter(|_| runs);
        let project = project.clone();
        let told = self.blocking(move |this| {
            let task = &mut details.task;
            this.tell_why_now(&project, [(id, task.state, &mut task.reason)]);
            // It is next to the database, and not on the disk of a worktree, which can be away.
            details.kept_output = task_dir::kept(&this.0.nook, &project, id.into());
            details
        });
        Ok(told.await)
    }
}
