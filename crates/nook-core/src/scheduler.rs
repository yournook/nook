//! Starting tasks within the limit of their project.
//!
//! At most `max_parallel` tasks of a project are active, that is Preparing,
//! Running, or Verifying. The rest wait in Queued and start in the order they
//! were requested, which is the order of their IDs. The event store is the only
//! record of the queue and of the slots, so a restarted daemon goes on from it.
//!
//! When a task ends, the scheduler starts queued tasks until the slots are
//! full again. The limit is read from `nook.toml` on the default branch each
//! time, so a committed change takes effect without a restart.
//!
//! A client can wait until a task has ended and can interrupt one. The state in
//! the event store decides both; the scheduler only wakes the waiting clients
//! and passes the interruption to the step that runs.

use std::collections::HashMap;
use std::num::NonZeroUsize;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use tokio::sync::watch;
use tokio::task::{JoinSet, spawn_blocking};

use crate::Error;
use crate::agent::{self, AgentRun};
use crate::check::{self, CheckRun};
use crate::commit;
use crate::config::{self, LoadedConfig};
use crate::daemon::Supervisor;
use crate::environment::Environment;
use crate::error::describe;
use crate::event::{StateChanged, TaskCreated};
use crate::paths::NookDir;
use crate::project::{Project, ProjectName, Registry};
use crate::refs;
use crate::status::{self, TaskDetails};
use crate::store::EventStore;
use crate::task::{Task, TaskId, TaskState};
use crate::transition::Trigger;
use crate::worktree::{self, BranchName, Cleaned};

/// Runs the tasks of every project. Clones share the same tasks.
#[derive(Debug, Clone)]
pub struct Scheduler(Arc<Inner>);

#[derive(Debug)]
struct Inner {
    nook: NookDir,
    supervisor: Arc<Supervisor>,
    environment: Environment,
    /// The tasks that are running, or `None` once closed. Locked while a task
    /// is started, so that no task becomes active after the close.
    running: Mutex<Option<Running>>,
    /// Changes whenever a task has ended.
    ended: watch::Sender<()>,
}

/// The tasks that are running.
#[derive(Debug, Default)]
struct Running {
    tasks: JoinSet<()>,
    /// Set to true to interrupt the task.
    interrupts: HashMap<(ProjectName, TaskId), watch::Sender<bool>>,
}

impl Running {
    /// Runs `task`, which is Preparing, on `scheduler`.
    fn start(&mut self, scheduler: &Scheduler, project: &ProjectName, task: Task) {
        let (interrupt, interrupted) = watch::channel(false);
        self.interrupts
            .insert((project.clone(), task.id), interrupt);
        self.tasks
            .spawn(scheduler.clone().run(project.clone(), task, interrupted));
    }
}

/// Completes when the task is interrupted, also if it already was.
async fn interruption(mut interrupted: watch::Receiver<bool>) {
    if interrupted.wait_for(|&yes| yes).await.is_err() {
        // The scheduler closed, so no interruption can come anymore.
        std::future::pending::<()>().await;
    }
}

impl Scheduler {
    /// A scheduler that has started nothing. `environment` is the one that the
    /// `[env]` of each project is applied to.
    #[must_use]
    pub fn new(nook: NookDir, supervisor: Arc<Supervisor>, environment: Environment) -> Self {
        Self(Arc::new(Inner {
            nook,
            supervisor,
            environment,
            running: Mutex::new(Some(Running::default())),
            ended: watch::Sender::new(()),
        }))
    }

    /// Creates a task that asks the agent of `project` to do `prompt`, and
    /// returns it without waiting for it: Preparing if a slot is free, and
    /// Queued otherwise. `branch` is the name of the branch to create and
    /// defaults to [`BranchName::for_task`].
    ///
    /// # Errors
    ///
    /// Returns [`Error::DaemonStopping`] once the scheduler is closed,
    /// [`Error::ProjectNotFound`] if there is no such project, and the errors
    /// of [`config::load`], [`BranchName::parse`] and
    /// [`EventStore::request_task`].
    ///
    /// # Panics
    ///
    /// Panics if creating the task panics.
    pub async fn request(
        &self,
        project: ProjectName,
        branch: Option<String>,
        prompt: String,
    ) -> Result<Task, Error> {
        let this = self.clone();
        spawn_blocking(move || this.request_now(&project, branch, prompt))
            .await
            .expect("creating a task does not panic")
    }

    fn request_now(
        &self,
        project: &ProjectName,
        branch: Option<String>,
        prompt: String,
    ) -> Result<Task, Error> {
        let (registered, loaded) = load(&self.0.nook, project)?;
        let limit = loaded.config.max_parallel;
        let branch = branch
            .map(|name| BranchName::parse(&registered.git_dir, &name))
            .transpose()?;
        let mut store = EventStore::open(&self.0.nook, project)?;
        let mut running = self.running();
        let running = running.as_mut().ok_or(Error::DaemonStopping)?;
        let task = store.request_task(limit, |id, trigger| {
            let branch = branch.unwrap_or_else(|| BranchName::for_task(id));
            let reason = match trigger {
                Trigger::Run => "a slot was free".to_owned(),
                _ => format!("waiting for one of {limit} slots"),
            };
            let worktree = self.0.nook.task_worktree(project, &branch);
            TaskCreated::new(trigger, branch.as_str().to_owned(), worktree, reason)
                .map(|created| created.with_prompt(prompt))
        })?;
        if task.state == TaskState::Preparing {
            running.start(self, project, task.clone());
            return Ok(task);
        }
        // Usually the slots are full and there is nothing to start. There is if
        // the limit was raised or could not be read earlier, and the new task
        // may then start too.
        let current = self
            .fill(running, &mut store, project, limit)
            .and_then(|()| store.task(task.id));
        Ok(current.unwrap_or_else(|error| {
            // The task is recorded, so the request did not fail.
            tracing::error!(
                project = project.as_str(),
                error = describe(&error),
                "could not start the queued tasks of the project"
            );
            task
        }))
    }

    /// Waits until the task has ended, that is until it is Passed, Failed,
    /// Error, or Cleaned, and returns it.
    ///
    /// # Errors
    ///
    /// Returns [`Error::ProjectNotFound`] and [`Error::TaskNotFound`] if there
    /// is no such project or task, and the errors of reading the event store.
    ///
    /// # Panics
    ///
    /// Panics if reading the event store panics.
    pub async fn wait(&self, project: &ProjectName, id: TaskId) -> Result<Task, Error> {
        Registry::load(&self.0.nook)?.find_by_name(project)?;
        // Subscribed before the state is read, so that no end is missed.
        let mut ended = self.0.ended.subscribe();
        loop {
            let task = self
                .with_store(project, move |store| store.task(id))
                .await?;
            if task.state.is_finished() {
                return Ok(task);
            }
            ended
                .changed()
                .await
                .expect("the scheduler keeps the sender");
        }
    }

    /// The current state of every task of `project`, ordered by ID.
    ///
    /// # Errors
    ///
    /// Returns [`Error::ProjectNotFound`] if there is no such project, and the
    /// errors of reading the event store.
    ///
    /// # Panics
    ///
    /// Panics if reading the event store panics.
    pub async fn tasks(&self, project: &ProjectName) -> Result<Vec<Task>, Error> {
        Registry::load(&self.0.nook)?.find_by_name(project)?;
        self.with_store(project, EventStore::tasks).await
    }

    /// Everything that was recorded about the result of a task so far.
    ///
    /// # Errors
    ///
    /// Returns [`Error::ProjectNotFound`] and [`Error::TaskNotFound`] if there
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
        self.with_store(project, move |store| status::details(store, &logs, id))
            .await
    }

    /// Interrupts a task and returns without waiting for its end. An active
    /// task stops what it runs and ends in Error. A queued one is cancelled,
    /// so it ends in Cleaned without having started. One that has ended is left
    /// as it is.
    ///
    /// # Errors
    ///
    /// Returns [`Error::DaemonStopping`] once the scheduler is closed,
    /// [`Error::ProjectNotFound`] and [`Error::TaskNotFound`] if there is no
    /// such project or task, and the errors of [`EventStore::change_state`].
    ///
    /// # Panics
    ///
    /// Panics if interrupting the task panics.
    pub async fn interrupt(&self, project: ProjectName, id: TaskId) -> Result<(), Error> {
        let this = self.clone();
        spawn_blocking(move || this.interrupt_now(project, id))
            .await
            .expect("interrupting a task does not panic")
    }

    fn interrupt_now(&self, project: ProjectName, id: TaskId) -> Result<(), Error> {
        Registry::load(&self.0.nook)?.find_by_name(&project)?;
        let mut store = EventStore::open(&self.0.nook, &project)?;
        // Held to the end, so that a queued task does not start meanwhile.
        let running = self.running();
        let running = running.as_ref().ok_or(Error::DaemonStopping)?;
        let task = store.task(id)?;
        if let Some(interrupt) = running.interrupts.get(&(project, id)) {
            interrupt.send_replace(true);
        } else if task.state == TaskState::Queued {
            let change = StateChanged::new(
                task.state,
                Trigger::Cancel,
                "cancelled by the user while queued".to_owned(),
            )?;
            store.change_state(id, change)?;
            self.0.ended.send_replace(());
        }
        Ok(())
    }

    /// Cleans a task as [`worktree::clean`] does: removes the worktree of a
    /// finished one, and its branch if that is merged into the base branch of
    /// the project, and cancels a queued one.
    ///
    /// # Errors
    ///
    /// Returns [`Error::ProjectNotFound`] if there is no such project, and the
    /// errors of [`config::load`] and [`worktree::clean`].
    ///
    /// # Panics
    ///
    /// Panics if cleaning the task panics.
    pub async fn clean(&self, project: ProjectName, id: TaskId) -> Result<Cleaned, Error> {
        let this = self.clone();
        spawn_blocking(move || this.clean_now(&project, id))
            .await
            .expect("cleaning a task does not panic")
    }

    fn clean_now(&self, project: &ProjectName, id: TaskId) -> Result<Cleaned, Error> {
        let (registered, loaded) = load(&self.0.nook, project)?;
        let base = worktree::base_branch(&registered.git_dir, &loaded.config)?;
        let mut store = EventStore::open(&self.0.nook, project)?;
        // `running` is not locked: git may take long, and if a queued task
        // starts meanwhile, the store refuses to cancel it.
        let cleaned = worktree::clean(&mut store, &registered.git_dir, id, &base)?;
        self.0.ended.send_replace(());
        Ok(cleaned)
    }

    /// Starts the queued tasks of every project, as far as slots are free. A
    /// project that cannot be read is logged and its tasks stay queued.
    pub(crate) async fn start_queued(&self) {
        match Registry::load(&self.0.nook) {
            Ok(registry) => {
                for project in registry.projects() {
                    if self.0.nook.database(&project.name).exists() {
                        self.start_queued_of(project.name).await;
                    }
                }
            }
            Err(error) => tracing::error!(%error, "could not start the queued tasks"),
        }
    }

    async fn start_queued_of(&self, project: ProjectName) {
        let this = self.clone();
        // A panic is already reported by the panic hook.
        let _ = spawn_blocking(move || {
            if let Err(error) = this.try_start_queued_of(&project) {
                tracing::error!(
                    project = project.as_str(),
                    error = describe(&error),
                    "could not start the queued tasks of the project"
                );
            }
        })
        .await;
    }

    fn try_start_queued_of(&self, project: &ProjectName) -> Result<(), Error> {
        let mut store = EventStore::open(&self.0.nook, project)?;
        if !store.has_queued()? {
            return Ok(());
        }
        let limit = load(&self.0.nook, project)?.1.config.max_parallel;
        match self.running().as_mut() {
            Some(running) => self.fill(running, &mut store, project, limit),
            None => Ok(()),
        }
    }

    /// Starts queued tasks of `project` until `limit` are active.
    fn fill(
        &self,
        running: &mut Running,
        store: &mut EventStore,
        project: &ProjectName,
        limit: NonZeroUsize,
    ) -> Result<(), Error> {
        while let Some(task) = store.start_next(limit)? {
            running.start(self, project, task);
        }
        Ok(())
    }

    /// Runs a Preparing task to its end, then gives its slot to the next.
    async fn run(self, project: ProjectName, task: Task, interrupted: watch::Receiver<bool>) {
        tracing::info!(project = project.as_str(), task = %task.id, "started the task");
        if let Err(error) = self.run_to_end(&project, &task, &interrupted).await {
            tracing::error!(
                project = project.as_str(),
                task = %task.id,
                error = describe(&error),
                "could not record how the task ended"
            );
        }
        if let Some(running) = self.running().as_mut() {
            running.interrupts.remove(&(project.clone(), task.id));
        }
        self.0.ended.send_replace(());
        self.start_queued_of(project).await;
    }

    /// Runs `task` and makes sure that it is not active afterwards.
    async fn run_to_end(
        &self,
        project: &ProjectName,
        task: &Task,
        interrupted: &watch::Receiver<bool>,
    ) -> Result<(), Error> {
        let mut store = EventStore::open(&self.0.nook, project)?;
        let Err(error) = self.run_steps(&mut store, project, task, interrupted).await else {
            return Ok(());
        };
        let state = store.task(task.id)?.state;
        let trigger = match state {
            TaskState::Preparing => Trigger::PreparationFailed,
            TaskState::Running => Trigger::AgentFailed,
            TaskState::Verifying => Trigger::CheckNotStarted,
            // The step that failed has recorded it.
            TaskState::Queued
            | TaskState::Passed
            | TaskState::Failed
            | TaskState::Error
            | TaskState::Cleaned => return Ok(()),
        };
        let change = StateChanged::new(state, trigger, describe(&error))?;
        store.change_state(task.id, change)?;
        Ok(())
    }

    async fn run_steps(
        &self,
        store: &mut EventStore,
        project: &ProjectName,
        task: &Task,
        interrupted: &watch::Receiver<bool>,
    ) -> Result<(), Error> {
        let cancel = || interruption(interrupted.clone());
        let prompt = store.prompt(task.id)?;
        let (git_dir, repo, loaded, base_commit) = {
            let (nook, name, task) = (self.0.nook.clone(), project.clone(), task.clone());
            spawn_blocking(move || {
                let (project, loaded) = load(&nook, &name)?;
                let base = worktree::base_branch(&project.git_dir, &loaded.config)?;
                let base_commit = worktree::create(&project.git_dir, &task, &base)?;
                let repo = worktree::main_worktree(&project.git_dir)?;
                Ok::<_, Error>((project.git_dir, repo, loaded, base_commit))
            })
            .await
            .expect("creating a worktree does not panic")?
        };
        let config = &loaded.config;
        let environment = self.0.environment.with_overrides(&config.env);
        let logs = self.0.nook.task_logs(project, task.id);
        let supervisor = &*self.0.supervisor;
        worktree::prepare(
            supervisor,
            store,
            &repo,
            task,
            &config.worktree,
            &logs,
            cancel(),
        )
        .await?;

        let before = self
            .with_store(project, {
                let git_dir = git_dir.clone();
                move |store| refs::Snapshot::take(store, &git_dir)
            })
            .await?;
        let run = AgentRun {
            task,
            project,
            agent: &config.agent,
            prompt: &prompt,
            environment: &environment,
            logs: &logs,
        };
        let task = agent::run(supervisor, store, run, cancel()).await?;
        let changes = self
            .with_store(project, move |store| before.changes(store, &git_dir))
            .await
            .inspect_err(|error| {
                tracing::error!(
                    task = %task.id,
                    error = describe(error),
                    "could not compare the refs"
                );
            })?;
        let task = refs::record(store, task, changes)?;
        if task.state == TaskState::Verifying {
            let recorded = commit::run(store, &task, &base_commit, &config.worktree).await?;
            let run = CheckRun {
                task: &task,
                project,
                checks: &config.checks,
                commit: &recorded.commit,
                base_commit: &loaded.base_commit,
                environment: &environment,
                logs: &logs,
            };
            check::run(supervisor, store, run, cancel()).await?;
        }
        Ok(())
    }

    /// Runs `work` with the store of `project` where it may block.
    async fn with_store<T: Send + 'static>(
        &self,
        project: &ProjectName,
        work: impl FnOnce(&EventStore) -> Result<T, Error> + Send + 'static,
    ) -> Result<T, Error> {
        let (nook, project) = (self.0.nook.clone(), project.clone());
        spawn_blocking(move || work(&EventStore::open(&nook, &project)?))
            .await
            .expect("reading the store and the refs does not panic")
    }

    /// The number of tasks that are running, over all projects.
    pub(crate) fn active_tasks(&self) -> u32 {
        self.running().as_mut().map_or(0, |running| {
            while running.tasks.try_join_next().is_some() {}
            u32::try_from(running.tasks.len()).unwrap_or(u32::MAX)
        })
    }

    /// Starts no task from now on and returns the running ones. Dropping the
    /// returned set aborts them.
    pub(crate) fn close(&self) -> JoinSet<()> {
        self.running().take().unwrap_or_default().tasks
    }

    fn running(&self) -> MutexGuard<'_, Option<Running>> {
        // The set stays valid when a holder panics.
        self.0
            .running
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }
}

/// The project `name` and its configuration, as committed on the default
/// branch of its repository.
fn load(nook: &NookDir, name: &ProjectName) -> Result<(Project, LoadedConfig), Error> {
    let project = Registry::load(nook)?.find_by_name(name)?;
    let branch = config::default_branch(&project.git_dir)?;
    let loaded = config::load(&project.git_dir, &branch)?;
    Ok((project, loaded))
}
