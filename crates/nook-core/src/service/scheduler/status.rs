//! What the tasks of a project are and do now.

use std::cell::OnceCell;
use std::collections::BTreeMap;

use super::Scheduler;
use super::retry::retry_by_the_user;
use super::run_again::GoesOn;
use crate::Error;
use crate::records::activity::Activity;
use crate::records::config::{Config, LoadedConfig, load_project};
use crate::records::status::{self, IfResumed, TaskDetails, TaskReport, UnfinishedState};
use crate::records::store::EventStore;
use crate::records::task::history::History;
use crate::records::task::{Task, TaskId, TaskState};
use crate::repository::project::{Project, ProjectName, Registry};
use crate::run::resume;
use crate::run::start::not_done;
use crate::service::cause::{Accepted, InTheWay, NeedsYou, needs_you};
use crate::system::error::describe;
use crate::system::task_dir;

/// A project with its settings, or why they cannot be read.
type Settings = Result<(Project, LoadedConfig), String>;

impl Scheduler {
    /// The current state of every task of `project`, ordered by ID, what its agent or its gate
    /// does, and what a person can do about those that need one.
    ///
    /// # Errors
    ///
    /// Fails if there is no such project or the event store cannot be read.
    pub async fn tasks(&self, project: &ProjectName) -> Result<Vec<TaskReport>, Error> {
        Registry::load(&self.0.nook)?.find_by_name(project)?;
        let (this, name) = (self.clone(), project.clone());
        self.with_store(project, move |store| {
            let tasks = store.tasks()?;
            let activities = this.read_activities(&name);
            let settings = OnceCell::new();
            let report = |mut task: Task| {
                task.tell(activities.get(&task.id).copied());
                task.not_closed = this.why_not_closed(&name, &task);
                let needs_you = this.what_it_needs(&name, store, &task, &settings);
                TaskReport {
                    needs_you: needs_you.map(Box::new),
                    ..task.into()
                }
            };
            Ok(tasks.into_iter().map(report).collect())
        })
        .await
    }

    /// Why `task` needs a person, and what helps. If its history cannot be read, only why, so that
    /// one task does not hide the others. `settings` keeps them from one task to the next.
    fn what_it_needs(
        &self,
        project: &ProjectName,
        store: &EventStore,
        task: &Task,
        settings: &OnceCell<Settings>,
    ) -> Option<NeedsYou> {
        let causes = task.causes();
        if causes.is_empty() {
            return None;
        }
        let known = store.history(task.id).and_then(|history| {
            let settings = settings.get_or_init(|| self.settings_of(project));
            let if_resumed = self.if_resumed(task, &history, settings);
            let accepted = self.accepted(store, task, &history, settings)?;
            Ok((history, if_resumed, accepted))
        });
        match known {
            Ok((history, if_resumed, accepted)) => {
                let logs = self.0.nook.task_logs(project, task.id);
                let mut details = status::outline(task.clone(), &logs, history);
                details.take_resume(if_resumed);
                needs_you(task, &accepted, &details)
            }
            Err(error) => {
                let error = describe(&error);
                tracing::warn!(task = %task.id, error, "could not read what helps the task");
                let actions = Vec::new();
                Some(NeedsYou { causes, actions })
            }
        }
    }

    fn settings_of(&self, project: &ProjectName) -> Settings {
        load_project(&self.0.nook, project).map_err(|error| describe(&error))
    }

    /// What Nook accepts now for `task`.
    fn accepted(
        &self,
        store: &EventStore,
        task: &Task,
        history: &History,
        settings: &Settings,
    ) -> Result<Accepted, Error> {
        let in_the_way = match settings {
            Err(why) => InTheWay {
                settings: Some(why.clone()),
                ..InTheWay::default()
            },
            Ok((project, loaded)) => {
                let config = &loaded.config;
                let fix = config.agent(history.agent()).map(drop);
                // As if the user asked for it without a text. It counts only if the task allows it.
                let retry = retry_by_the_user(task, history, config, None, None, GoesOn::No);
                let why = |refused: Result<(), Error>| refused.err().map(|error| describe(&error));
                InTheWay {
                    settings: None,
                    fix: why(fix),
                    retry: why(retry.map(drop)),
                    room: self.no_room_for(store, task, project, config)?,
                }
            }
        };
        let not_done = not_done(store, task)?;
        Ok(Accepted::of(task, history, not_done, in_the_way))
    }

    /// Why no gate of the ended `task` can start now, if something holds it back.
    fn no_room_for(
        &self,
        store: &EventStore,
        task: &Task,
        project: &Project,
        config: &Config,
    ) -> Result<Option<String>, Error> {
        if !task.state.is_finished() {
            return Ok(None);
        }
        let short = self.measure(project, config);
        let limits = match self.running().as_ref() {
            Some(running) => running.limits(config, &short),
            // A daemon that stops soon answers nothing either.
            None => return Ok(None),
        };
        match store.ensure_free(&limits, task.id) {
            Ok(()) => Ok(None),
            Err(Error::HeldBack { hold }) => Ok(Some(hold.to_string())),
            Err(error @ Error::ProjectStopped { .. }) => Ok(Some(describe(&error))),
            Err(error) => Err(error),
        }
    }

    /// What a resume of `task` does now, or why it cannot be resumed.
    fn if_resumed(
        &self,
        task: &Task,
        history: &History,
        settings: &Settings,
    ) -> Result<IfResumed, String> {
        let accounts = &self.0.accounts;
        let config = { settings.as_ref() }.map(|(_, loaded)| &loaded.config);
        let config = || config.cloned().map_err(|why| Error::other(why.clone()));
        resume::if_resumed(task, history, accounts, config)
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

    /// Everything that was recorded about the result of a task so far, what its agent or its gate
    /// does, and what a person can do about it if it needs one. Also what is in its worktree now,
    /// and new commits on its branch are recorded.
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
        // First, because the details have the commits that it finds.
        let worktree_now = self.look_at_worktree(project, id).await;
        let mut details = self.recorded_details(project, id).await?;
        details.worktree_now = worktree_now;
        Ok(details)
    }

    /// Like [`task_details`](Self::task_details), but without a look at the branch and the
    /// worktree, for which Git reads every file.
    ///
    /// # Errors
    ///
    /// Fails as that does.
    pub(crate) async fn recorded_details(
        &self,
        project: &ProjectName,
        id: TaskId,
    ) -> Result<TaskDetails, Error> {
        Registry::load(&self.0.nook)?.find_by_name(project)?;
        let logs = self.0.nook.task_logs(project, id);
        let (this, name) = (self.clone(), project.clone());
        let read = self.with_store(project, move |store| {
            let (details, known) = status::details_and(store, &logs, id, |task, history| {
                let settings = this.settings_of(&name);
                let if_resumed = this.if_resumed(task, history, &settings);
                let accepted = this.accepted(store, task, history, &settings);
                (if_resumed, accepted, task.clone())
            })?;
            let (if_resumed, accepted, task) = known;
            Ok((details, if_resumed, accepted?, task))
        });
        let (mut details, if_resumed, accepted, mut task) = read.await?;
        details.take_resume(if_resumed);
        let activity = self.activities(project).await.get(&id).copied();
        let mut checks = details.unfinished_checks.iter();
        let check_runs = checks.any(|check| check.state == UnfinishedState::Running);
        let runs = details.task.state == TaskState::Running || check_runs;
        details.task.activity = activity.filter(|_| runs);
        task.tell(activity);
        task.not_closed = self.why_not_closed(project, &task);
        details.task.needs_you = needs_you(&task, &accepted, &details).map(Box::new);
        let project = project.clone();
        let told = self.blocking(move |this| {
            details.kept_output = task_dir::kept(&this.0.nook, &project, id);
            details
        });
        Ok(told.await)
    }
}

#[cfg(test)]
mod tests;
