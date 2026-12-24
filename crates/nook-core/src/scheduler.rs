//! Starting tasks within the limit of their project.
//!
//! At most `max_parallel` tasks of a project are active, that is Preparing,
//! Running, or Verifying. The rest wait in Queued and start in the order that
//! [`crate::queue`] says. A conversation takes no slot and waits for none, because the user is
//! there. A task that needs others waits in Waiting until they are done, see
//! [`crate::dependency`], and is queued then. The event store is the only record of all
//! this, so a restarted daemon goes on from it.
//!
//! When a task ends or is approved, the scheduler starts queued tasks until the slots
//! are full again. The limit is read from both `nook.toml` files each time, so a
//! change takes effect without a restart. After a lower limit, the tasks that run go on,
//! and none starts until there are fewer.
//!
//! At most one exclusive check runs at a time, over the tasks of every project. The
//! others wait in the order in which they got there, see [`crate::exclusive`], and
//! their tasks keep their slots.
//!
//! A client can wait until a task has ended and can interrupt one. The state in
//! the event store decides both; the scheduler only wakes the waiting clients
//! and passes the interruption to the step that runs.
//!
//! A task that has passed is pushed and gets its pull request, see `push.rs`. The pull
//! requests of the tasks are followed on GitHub, see `follow.rs`, and merged or closed there
//! when the user says so, see `end.rs`.
//!
//! The event store can fail for a while, for example on a full disk. The end of
//! a task and the start of the next one are then tried again until the store
//! works, and a waiting client keeps waiting.

mod clean;
mod conversation;
mod decision;
mod end;
mod fix;
mod follow;
mod interrupt;
mod issue;
mod note_issue;
mod project;
mod pull_request;
mod push;
mod queue;
mod recheck;
mod request;
mod retry;
mod run_again;
mod session;
mod status;
mod subscription;
mod task_log;
mod trial;
mod update;

use std::collections::{HashMap, HashSet};
use std::panic::resume_unwind;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use tokio::sync::{Notify, watch};
use tokio::task::{JoinSet, spawn_blocking};
use tokio::time::sleep;

use crate::Error;
use crate::changes;
use crate::config::{LoadedConfig, load_project};
use crate::environment::Environment;
use crate::error::describe;
use crate::event::StateChanged;
use crate::exclusive::Line;
use crate::lock::ProjectLock;
use crate::operation::{Answer, Hooks, Message};
use crate::paths::NookDir;
use crate::project::{Project, ProjectName, Registry};
use crate::store::{EventStore, Stores};
use crate::supervisor::Supervisor;
use crate::task::{Task, TaskId, TaskState};
use crate::task_run::{TaskRun, with_store};
use crate::terminal::{self, Host, Terminal};
use crate::transition::Trigger;

pub(crate) use follow::INTERVAL as FOLLOW_INTERVAL;
use pull_request::Pushing;
pub use request::{NewTask, Work};

/// How long to wait before the event store is tried again after it failed.
const STORE_RETRY: Duration = Duration::from_secs(1);

/// Runs the tasks of every project. Clones share the same tasks.
#[derive(Debug, Clone)]
pub struct Scheduler(Arc<Inner>);

#[derive(Debug)]
struct Inner {
    nook: NookDir,
    supervisor: Arc<Supervisor>,
    environment: Environment,
    /// Where the exclusive checks of every project wait for their turn.
    line: Line,
    /// Where the agents ask before each operation.
    hooks: Hooks,
    /// The tasks that are running, or `None` once closed. Locked while a task
    /// is started, so that no task becomes active after the close.
    running: Mutex<Option<Running>>,
    /// Changes whenever a task has ended.
    ended: watch::Sender<()>,
    /// The event stores, which signal every event recorded in any project.
    stores: Stores,
    /// Wakes the one that follows the pull requests after a push.
    pushed: Notify,
    /// Wakes the one that pushes the tasks: one may have passed, or a push is over.
    to_push: Notify,
    /// Locked while the issues of a project are read and its tasks follow them, so that a
    /// client and the one that follows GitHub do not make two tasks of one issue.
    issues: Mutex<()>,
}

/// The tasks that are running.
#[derive(Debug, Default)]
struct Running {
    tasks: JoinSet<()>,
    controls: HashMap<(ProjectName, TaskId), Controls>,
    /// The project of every clean and drop that is going on. No queued task of it
    /// starts meanwhile, because its worktree may be removed.
    closing: Vec<ProjectName>,
    /// The tasks that are being pushed, so that no two requests open a pull request
    /// for the same one.
    pushing: HashSet<(ProjectName, TaskId)>,
    /// The projects whose gates are being tried.
    trying: HashSet<ProjectName>,
}

/// What reaches a task that is running.
#[derive(Debug)]
struct Controls {
    /// Set to true to interrupt the task.
    interrupt: watch::Sender<bool>,
    /// The terminal of the agent, which is never used if the task is not
    /// interactive.
    terminal: Terminal,
    /// What the agent of a conversation has changed so far.
    changes: changes::Shared,
}

/// Keeps the queued tasks of a project from starting until it is dropped.
struct QueuePause<'a> {
    scheduler: &'a Scheduler,
    project: &'a ProjectName,
}

impl<'a> QueuePause<'a> {
    fn new(scheduler: &'a Scheduler, project: &'a ProjectName) -> Self {
        if let Some(running) = scheduler.running().as_mut() {
            running.closing.push(project.clone());
        }
        Self { scheduler, project }
    }
}

impl Drop for QueuePause<'_> {
    fn drop(&mut self) {
        if let Some(running) = self.scheduler.running().as_mut()
            && let Some(index) = running.closing.iter().position(|name| name == self.project)
        {
            running.closing.swap_remove(index);
        }
    }
}

impl Running {
    /// Runs `task`, which is Preparing, Running for a conversation, or Verifying for a
    /// recheck, on `scheduler` with `loaded`, the project and its configuration as they
    /// were just read.
    fn start(
        &mut self,
        scheduler: &Scheduler,
        project: &ProjectName,
        task: Task,
        loaded: &(Project, LoadedConfig),
    ) {
        let (interrupt, interrupted) = watch::channel(false);
        let (host, terminal) = terminal::channel();
        let changes = changes::Shared::default();
        let controls = Controls {
            interrupt,
            terminal,
            changes: changes.clone(),
        };
        self.controls.insert((project.clone(), task.id), controls);
        let run = scheduler.clone().run(
            project.clone(),
            task,
            loaded.clone(),
            interrupted,
            (host, changes),
        );
        // A run that is over is kept until it is taken out.
        while self.tasks.try_join_next().is_some() {}
        self.tasks.spawn(run);
    }
}

impl Scheduler {
    /// A scheduler that has started nothing. `environment` is the one that the
    /// `[env]` of each project is applied to.
    #[must_use]
    pub fn new(nook: NookDir, supervisor: Arc<Supervisor>, environment: Environment) -> Self {
        let stores = Stores::new(nook.clone());
        Self(Arc::new(Inner {
            hooks: Hooks::new(&nook, stores.clone()),
            stores,
            nook,
            supervisor,
            environment,
            line: Line::default(),
            running: Mutex::new(Some(Running::default())),
            ended: watch::Sender::new(()),
            pushed: Notify::new(),
            to_push: Notify::new(),
            issues: Mutex::new(()),
        }))
    }

    /// Where the agents say what they do.
    pub(crate) fn hooks(&self) -> &Hooks {
        &self.0.hooks
    }

    /// What starts and stops the agents.
    pub(crate) fn supervisor(&self) -> &Supervisor {
        &self.0.supervisor
    }

    /// Keeps and answers what an agent says, as [`Hooks::hear`] does.
    pub(crate) async fn hear_agent(
        &self,
        secret: String,
        message: Message,
    ) -> Result<Answer, Error> {
        self.blocking(move |this| this.hooks().hear(&secret, message))
            .await
    }

    /// Starts `task`, which was just recorded, unless it has to wait. `loaded` is as for
    /// [`Running::start`]. Returns the task as it is then.
    fn start_requested(
        &self,
        running: &mut Running,
        store: &mut EventStore,
        project: &ProjectName,
        loaded: &(Project, LoadedConfig),
        task: Task,
    ) -> Task {
        if !task.state.is_pending() {
            running.start(self, project, task.clone(), loaded);
            return task;
        }
        // Usually the slots are full and there is nothing to start. There is if
        // the limit was raised or could not be read earlier, and the new task
        // may then start too.
        let current = self
            .fill(running, store, project, loaded)
            .and_then(|()| store.task(task.id));
        current.unwrap_or_else(|error| {
            // The task is recorded, so the request did not fail.
            tracing::error!(
                project = project.as_str(),
                error = describe(&error),
                "could not start the queued tasks of the project"
            );
            task
        })
    }

    /// Waits until the task has ended, that is until it is Needs review,
    /// Passed, Failed, Error, or closed, and returns it. Keeps waiting
    /// while the event store cannot be read.
    ///
    /// # Errors
    ///
    /// Returns [`Error::ProjectNotFound`] and [`Error::TaskNotFound`] if there
    /// is no such project or task. Also fails if a newer nook has migrated the event
    /// store.
    ///
    /// # Panics
    ///
    /// Panics if reading the event store panics.
    pub async fn wait(&self, project: &ProjectName, id: TaskId) -> Result<Task, Error> {
        Registry::load(&self.0.nook)?.find_by_name(project)?;
        // Subscribed before the state is read, so that no end is missed.
        let mut ended = self.0.ended.subscribe();
        loop {
            let name = project.clone();
            let task = self
                .until_store_works(
                    id,
                    "could not read a task that a client waits for",
                    move |this| this.open_store(&name)?.task(id),
                )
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

    /// Tells those who wait that a task may have ended, and starts queued tasks,
    /// because a slot may have become free during the pause.
    fn after_closing(&self, project: &ProjectName) {
        self.0.ended.send_replace(());
        self.start_queued_of_now(project);
    }

    /// Takes the project lock once the run of task `id` that ended is over, and returns
    /// it with what `check` returns under it.
    ///
    /// `check` refuses a task that has not ended. It is asked before the wait, so that a
    /// refusal does not wait, and again after it, because another request may have
    /// taken the lock first.
    ///
    /// The caller must not hold `running`.
    fn lock_when_over<T>(
        &self,
        project: &ProjectName,
        id: TaskId,
        check: impl Fn() -> Result<T, Error>,
    ) -> Result<(ProjectLock, T), Error> {
        let path = self.0.nook.project_lock(project);
        loop {
            let lock = ProjectLock::acquire(&path)?;
            let checked = check()?;
            // Only a holder of the lock starts another run of a task that has ended.
            if self.is_over(project, id)? {
                return Ok((lock, checked));
            }
            drop(lock);
            self.wait_until_over(project, id)?;
        }
    }

    /// Waits until the run of task `id` that ended has let go of everything: its
    /// interrupt, which is removed after the end is recorded, and its index, which
    /// is deleted when its Git is dropped. Waits for nothing if no run is on.
    ///
    /// The caller must not hold `running`, nor the project lock, which the run takes
    /// after its end is recorded.
    fn wait_until_over(&self, project: &ProjectName, id: TaskId) -> Result<(), Error> {
        // Subscribed before the entry is looked for, so that no end is missed.
        let mut ended = self.0.ended.subscribe();
        while !self.is_over(project, id)? {
            tokio::runtime::Handle::current()
                .block_on(ended.changed())
                .expect("the scheduler keeps the sender");
        }
        Ok(())
    }

    /// Whether no run of task `id` is on, not even one whose end is recorded.
    fn is_over(&self, project: &ProjectName, id: TaskId) -> Result<bool, Error> {
        let running = self.running();
        let running = running.as_ref().ok_or_else(Error::daemon_stopping)?;
        Ok(!running.controls.contains_key(&(project.clone(), id)))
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
        let _ = spawn_blocking(move || this.start_queued_of_now(&project)).await;
    }

    /// Starts the queued tasks of `project`, as far as slots are free, or logs why not.
    fn start_queued_of_now(&self, project: &ProjectName) {
        if let Err(error) = self.try_start_queued_of(project) {
            tracing::error!(
                project = project.as_str(),
                error = describe(&error),
                "could not start the queued tasks of the project"
            );
        }
    }

    fn try_start_queued_of(&self, project: &ProjectName) -> Result<(), Error> {
        // Checked first, so that a broken store does not delay the shutdown.
        if self.running().is_none() {
            return Ok(());
        }
        let mut store = self.open_store(project)?;
        if !store.has_queued()? {
            return Ok(());
        }
        let loaded = load_project(&self.0.nook, project)?;
        match self.running().as_mut() {
            Some(running) => self.fill(running, &mut store, project, &loaded),
            None => Ok(()),
        }
    }

    /// Starts queued tasks of `project` until as many slots are in use as `loaded`, which
    /// is as for [`Running::start`], allows.
    fn fill(
        &self,
        running: &mut Running,
        store: &mut EventStore,
        project: &ProjectName,
        loaded: &(Project, LoadedConfig),
    ) -> Result<(), Error> {
        if running.closing.contains(project) {
            return Ok(());
        }
        while let Some(task) = store.start_next(loaded.1.config.max_parallel)? {
            running.start(self, project, task, loaded);
        }
        Ok(())
    }

    /// Runs an active task to its end, then gives its slot to the next.
    async fn run(
        self,
        project: ProjectName,
        task: Task,
        loaded: (Project, LoadedConfig),
        interrupted: watch::Receiver<bool>,
        session: (Host, changes::Shared),
    ) {
        tracing::info!(project = project.as_str(), task = %task.id, "started the task");
        if let Err(error) = self
            .run_to_end(&project, &task, loaded, &interrupted, session)
            .await
        {
            tracing::error!(
                project = project.as_str(),
                task = %task.id,
                error = describe(&error),
                "could not record how the task ended"
            );
        }
        if let Some(running) = self.running().as_mut() {
            let key = (project.clone(), task.id);
            // A task that waits again because of a conflict can run again before this, with
            // controls of its own.
            let is_of_this_run =
                |it: &Controls| it.interrupt.subscribe().same_channel(&interrupted);
            if running.controls.get(&key).is_some_and(is_of_this_run) {
                running.controls.remove(&key);
            }
        }
        self.0.ended.send_replace(());
        self.0.to_push.notify_one();
        let started = self.until_store_works(
            task.id,
            "could not start the queued tasks of the project",
            {
                let project = project.clone();
                move |this| this.try_start_queued_of(&project)
            },
        );
        if let Err(error) = started.await {
            tracing::error!(
                project = project.as_str(),
                error = describe(&error),
                "could not start the queued tasks of the project"
            );
        }
    }

    /// Runs `task` and makes sure that it is not active afterwards. If the
    /// event store fails, this takes until the store works again.
    async fn run_to_end(
        &self,
        project: &ProjectName,
        task: &Task,
        (registered, loaded): (Project, LoadedConfig),
        interrupted: &watch::Receiver<bool>,
        (host, changes): (Host, changes::Shared),
    ) -> Result<(), Error> {
        // Left here if the agent is never started, so that the session ends for the
        // clients only after the error is recorded.
        let mut host = Some(host);
        let steps = async {
            let mut store = self.open_store(project)?;
            let Inner {
                nook,
                stores,
                supervisor,
                environment,
                line,
                hooks,
                ..
            } = &*self.0;
            let run = TaskRun {
                nook,
                stores,
                supervisor,
                line,
                hooks,
                interrupted,
                project,
                git_dir: registered.git_dir,
                environment: environment.with_overrides(&loaded.config.env),
                daemon_environment: environment,
                loaded,
            };
            run.run(&mut store, task, &mut host, &changes).await
        };
        let Err(error) = steps.await else {
            return Ok(());
        };
        let (project, id, reason) = (project.clone(), task.id, describe(&error));
        self.until_store_works(id, "could not record how the task ended", move |this| {
            this.record_error(&project, id, reason.clone())
        })
        .await
    }

    /// Reads the store of `project` where it may block.
    pub(crate) async fn with_store<T: Send + 'static>(
        &self,
        project: &ProjectName,
        work: impl FnOnce(&EventStore) -> Result<T, Error> + Send + 'static,
    ) -> Result<T, Error> {
        with_store(&self.0.stores, project, |store| work(store)).await
    }

    /// Does `work` on a thread where it may block, and returns what it returns. A request
    /// leaves the async world here. A panic of `work` goes on in the caller.
    pub(crate) async fn blocking<T: Send + 'static>(
        &self,
        work: impl FnOnce(&Self) -> T + Send + 'static,
    ) -> T {
        let this = self.clone();
        let done = spawn_blocking(move || work(&this)).await;
        done.unwrap_or_else(|error| resume_unwind(error.into_panic()))
    }

    fn follow_issues_alone(&self) -> MutexGuard<'_, ()> {
        self.0.issues.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn open_store(&self, project: &ProjectName) -> Result<EventStore, Error> {
        self.0.stores.open(project)
    }

    /// Moves the task to Error because of `reason`, unless it is not active.
    fn record_error(&self, project: &ProjectName, id: TaskId, reason: String) -> Result<(), Error> {
        let mut store = self.open_store(project)?;
        let state = store.task(id)?.state;
        let trigger = match state {
            TaskState::Preparing => Trigger::PreparationFailed,
            TaskState::Running => Trigger::AgentFailed,
            TaskState::Verifying => Trigger::CheckNotStarted,
            // The step that failed has recorded it.
            TaskState::Waiting
            | TaskState::Queued
            | TaskState::NeedsReview
            | TaskState::Passed
            | TaskState::Failed
            | TaskState::Error
            | TaskState::Cleaned
            | TaskState::Dropped
            | TaskState::Merged => return Ok(()),
        };
        store.change_state(id, StateChanged::new(state, trigger, reason)?)?;
        Ok(())
    }

    /// Repeats `work` where it may block until it ends in anything but a failure
    /// of the event store, and returns that. The log names `task` and says with
    /// `failure` what did not work.
    async fn until_store_works<T: Send + 'static>(
        &self,
        task: TaskId,
        failure: &str,
        work: impl Fn(&Self) -> Result<T, Error> + Clone + Send + 'static,
    ) -> Result<T, Error> {
        let mut logged = false;
        loop {
            let error = match self.blocking(work.clone()).await {
                Err(error @ Error::EventStore { .. }) => error,
                result => return result,
            };
            // Once only, because the log may be on the same full disk.
            if !logged {
                tracing::error!(
                    %task,
                    error = describe(&error),
                    "{failure}; trying again until the event store works"
                );
                logged = true;
            }
            sleep(STORE_RETRY).await;
        }
    }

    /// The number of tasks and trials that are running, over all projects.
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

#[cfg(test)]
mod exclusive_tests;

#[cfg(test)]
mod rules;

#[cfg(test)]
mod tests {
    use std::fs;
    use std::num::NonZeroUsize;
    use std::sync::Arc;
    use std::thread;
    use std::time::{Duration, Instant};

    use nook_test_support::{TempHome, TestRepo, run_until_stopped, wait_until};
    use tokio::sync::oneshot;
    use tokio::task::spawn_blocking;
    use tokio::time::{resume, timeout};

    use super::{STORE_RETRY, Scheduler};
    use crate::Error;
    use crate::branch::BranchName;
    use crate::config::load_project;
    use crate::event::{Event, TaskCreated};
    use crate::lock::ProjectLock;
    use crate::paths::NookDir;
    use crate::project::ProjectName;
    use crate::scheduler::{NewTask, Work};
    use crate::store::EventStore;
    use crate::supervisor::Supervisor;
    use crate::task::{Task, TaskId, TaskState};

    /// The paused clock moves on only when every task is idle and no blocking
    /// work runs. The timeout therefore passes exactly when both the scheduler
    /// and the waiting client have met the broken store and wait to try again.
    #[tokio::test(start_paused = true)]
    async fn a_task_whose_store_cannot_be_opened_ends_once_it_can() {
        let home = TempHome::new();
        let repo = TestRepo::init(home.path().join("repo"));
        repo.write_nook_toml(
            "max_parallel = 1\n[[agent]]\nname = \"fake\"\ncommand = \"true\"\nargs = [\"{prompt}\"]\n\
             [[gate]]\nname = \"test\"\ncommand = \"true\"\n",
        );
        repo.commit("initial commit");
        let nook = NookDir::new(home.nook_dir());
        let project: ProjectName = "app".parse().unwrap();
        home.register_project("app", repo.path());
        let mut store = EventStore::open(&nook, &project).unwrap();
        let mut request = || {
            let created = store.request_task(NonZeroUsize::MIN, false, &[], |id, trigger| {
                let branch = BranchName::for_task(id);
                let worktree = nook.task_worktree(&project, &branch);
                let branch = branch.as_str().to_owned();
                TaskCreated::new(trigger, branch, worktree, "requested".to_owned())
                    .map(|created| created.with_prompt("a prompt".to_owned()))
            });
            created.unwrap()
        };
        let (first, second) = (request(), request());
        let environment = [("PATH", "/usr/bin:/bin")].into_iter().collect();
        let scheduler = Scheduler::new(nook.clone(), Arc::new(Supervisor::new()), environment);
        let loaded = load_project(&nook, &project).unwrap();

        // A file where the directory of the database should be.
        let dir = nook.project_dir(&project);
        let aside = home.path().join("aside");
        fs::rename(&dir, &aside).unwrap();
        fs::write(&dir, "").unwrap();
        let id = first.id;
        let running = scheduler.running().as_mut().map(|running| {
            running.start(&scheduler, &project, first, &loaded);
        });
        assert!(running.is_some(), "the scheduler is open");
        let early = timeout(STORE_RETRY / 2, scheduler.wait(&project, id)).await;
        assert!(early.is_err(), "the client should still wait: {early:?}");

        fs::remove_file(&dir).unwrap();
        fs::rename(&aside, &dir).unwrap();
        resume();

        let first = scheduler.wait(&project, id).await.unwrap();
        assert_eq!(first.state, TaskState::Error);
        assert!(first.reason.contains("could not create"), "{first:?}");
        let second = scheduler.wait(&project, second.id).await.unwrap();
        assert_eq!(second.state, TaskState::NeedsReview, "{second:?}");
    }

    /// Asks for another run of `kind` of a Failed task of the project `app`. The request reads
    /// the configuration and then waits for `running`, and `meanwhile` happens then. Returns
    /// what the request answered, and the state of the task after it.
    async fn another_run_while(
        kind: &str,
        meanwhile: impl FnOnce(&NookDir, &ProjectName, &mut Option<super::Running>),
    ) -> (Result<Task, Error>, TaskState) {
        let home = TempHome::new();
        let repo = TestRepo::init(home.path().join("repo"));
        repo.write_nook_toml(
            "[[agent]]\nname = \"fake\"\ncommand = \"true\"\nargs = [\"{prompt}\"]\n\
             interactive_args = [\"{prompt}\"]\n\
             [[gate]]\nname = \"test\"\ncommand = \"false\"\n",
        );
        repo.commit("initial commit");
        let nook = NookDir::new(home.nook_dir());
        let project: ProjectName = "app".parse().unwrap();
        home.register_project("app", repo.path());
        let environment = [("PATH", "/usr/bin:/bin")].into_iter().collect();
        let scheduler = Scheduler::new(nook.clone(), Arc::new(Supervisor::new()), environment);
        let prompt = "a prompt".to_owned();
        let request = scheduler.request(NewTask::new(project.clone(), Work::Prompt(prompt)));
        let id = request.await.unwrap().id;
        let task = scheduler.wait(&project, id).await.unwrap();
        assert_eq!(task.state, TaskState::Failed, "{task:?}");
        block_until("the run is over", || {
            scheduler.is_over(&project, id).unwrap()
        });

        let mut held = scheduler.running();
        let asked = thread::spawn({
            let (scheduler, project) = (scheduler.clone(), project.clone());
            let runtime = tokio::runtime::Handle::current();
            let kind = kind.to_owned();
            move || match kind.as_str() {
                "recheck" => runtime.block_on(scheduler.recheck(project, id, Vec::new())),
                "retry" => runtime.block_on(scheduler.retry(project, id, None, None)),
                _ => runtime.block_on(scheduler.start_conversation(project, id)),
            }
        });
        // It takes the project lock after it has read the configuration.
        let lock = nook.project_lock(&project);
        block_until("the run holds the project lock", || {
            ProjectLock::try_acquire(&lock).unwrap().is_none()
        });
        meanwhile(&nook, &project, &mut held);
        drop(held);
        let asked = asked.join().unwrap();
        let store = EventStore::open(&nook, &project).unwrap();
        (asked, store.task(id).unwrap().state)
    }

    #[tokio::test]
    async fn another_run_does_not_start_in_a_project_that_was_removed_meanwhile() {
        for kind in ["recheck", "retry", "conversation"] {
            let (asked, state) = another_run_while(kind, |nook, project, _| {
                crate::project::unregister(nook, project).unwrap();
            })
            .await;
            let error = asked.unwrap_err();
            assert!(
                matches!(error, Error::ProjectNotFound { .. }),
                "{kind}: {error:?}"
            );
            assert_eq!(state, TaskState::Failed, "{kind}");
        }
    }

    #[tokio::test]
    async fn another_run_does_not_start_once_the_scheduler_is_closed() {
        for kind in ["recheck", "retry", "conversation"] {
            let (asked, state) = another_run_while(kind, |_, _, running| {
                drop(running.take());
            })
            .await;
            assert_eq!(
                asked.unwrap_err().to_string(),
                "the daemon is stopping and accepts no new processes",
                "{kind}"
            );
            assert_eq!(state, TaskState::Failed, "{kind}");
        }
    }

    #[tokio::test]
    async fn no_task_is_created_once_the_scheduler_is_closed() {
        let home = TempHome::new();
        let repo = TestRepo::init(home.path().join("repo"));
        repo.write_nook_toml("[[agent]]\nname = \"fake\"\ncommand = \"true\"\n");
        repo.commit("initial commit");
        let nook = NookDir::new(home.nook_dir());
        let project: ProjectName = "app".parse().unwrap();
        home.register_project("app", repo.path());
        let environment = [("PATH", "/usr/bin:/bin")].into_iter().collect();
        let scheduler = Scheduler::new(nook.clone(), Arc::new(Supervisor::new()), environment);
        drop(scheduler.close());

        let prompt = "a prompt".to_owned();
        let request = scheduler.request(NewTask::new(project.clone(), Work::Prompt(prompt)));

        assert_eq!(
            request.await.unwrap_err().to_string(),
            "the daemon is stopping and accepts no new processes"
        );
        let store = EventStore::open(&nook, &project).unwrap();
        assert_eq!(store.tasks().unwrap(), []);
    }

    /// A daemon that runs tasks all day keeps only the runs that may still go on.
    #[tokio::test]
    async fn the_runs_that_are_over_are_not_kept() {
        let home = TempHome::new();
        let repo = TestRepo::init(home.path().join("repo"));
        repo.write_nook_toml(
            "[[agent]]\nname = \"fake\"\ncommand = \"true\"\nargs = [\"{prompt}\"]\n\
             [[gate]]\nname = \"test\"\ncommand = \"true\"\n",
        );
        repo.commit("initial commit");
        let nook = NookDir::new(home.nook_dir());
        let project: ProjectName = "app".parse().unwrap();
        home.register_project("app", repo.path());
        let environment = [("PATH", "/usr/bin:/bin")].into_iter().collect();
        let scheduler = Scheduler::new(nook, Arc::new(Supervisor::new()), environment);
        for _ in 0..4 {
            let prompt = "a prompt".to_owned();
            let request = scheduler.request(NewTask::new(project.clone(), Work::Prompt(prompt)));
            let id = request.await.unwrap().id;
            scheduler.wait(&project, id).await.unwrap();
            block_until("the run is over", || {
                scheduler.is_over(&project, id).unwrap()
            });
        }

        let kept = scheduler.running().as_ref().unwrap().tasks.len();
        assert!(kept <= 2, "{kept} runs are kept");
    }

    /// Blocks until `is_so`, and panics if that takes too long.
    #[track_caller]
    fn block_until(what: &str, is_so: impl Fn() -> bool) {
        let start = Instant::now();
        while !is_so() {
            assert!(start.elapsed() < Duration::from_secs(60), "not yet: {what}");
            thread::sleep(Duration::from_millis(1));
        }
    }

    /// Interrupts a task in the step `during`, and lets `ask` ask for another run of it
    /// when the interrupted one has recorded Error and not yet compared the refs. Goes on
    /// with the interrupted run once `ask` waits for it, and checks that the task is then
    /// in the state `started`.
    ///
    /// The store signals an event after it has recorded it, and the signal waits while
    /// somebody looks at the channel. That holds the run, and with it the thread of the
    /// test, so everything meanwhile is done on other threads.
    pub(super) async fn run_again_while_the_earlier_run_ends(
        during: TaskState,
        started: TaskState,
        ask: fn(&Scheduler, &ProjectName, TaskId) -> Result<Task, Error>,
    ) {
        let runs = format!("exec {}", run_until_stopped());
        let (agent, gate) = match during {
            TaskState::Running => (runs.as_str(), "true"),
            _ => ("true", runs.as_str()),
        };
        let home = TempHome::new();
        let repo = TestRepo::init(home.path().join("repo"));
        repo.write_nook_toml(&format!(
            "[[agent]]\nname = \"fake\"\ncommand = \"/bin/sh\"\n\
             args = [\"-c\", \"{agent}\", \"{{prompt}}\"]\n\
             interactive_args = [\"-c\", \"{agent}\", \"{{prompt}}\"]\n\
             [[gate]]\nname = \"test\"\ncommand = \"{gate}\"\n"
        ));
        repo.commit("initial commit");
        let nook = NookDir::new(home.nook_dir());
        let project: ProjectName = "app".parse().unwrap();
        home.register_project("app", repo.path());
        let store = EventStore::open(&nook, &project).unwrap();
        let environment = [("PATH", "/usr/bin:/bin")].into_iter().collect();
        let scheduler = Scheduler::new(nook, Arc::new(Supervisor::new()), environment);
        let mut recorded = scheduler.0.stores.subscribe();
        let prompt = "a prompt".to_owned();
        let request = scheduler.request(NewTask::new(project.clone(), Work::Prompt(prompt)));
        let id = request.await.unwrap().id;
        // Nothing else is recorded before the step ends.
        let step_runs = async {
            while store.task(id).unwrap().state != during
                || !matches!(
                    store.events(id).unwrap().last().unwrap().event,
                    Event::ProcessGroupStarted(_)
                )
            {
                recorded.changed().await.unwrap();
            }
        };
        let in_time = timeout(Duration::from_secs(60), step_runs).await.is_ok();
        assert!(in_time, "not {during}: {:?}", store.task(id).unwrap());

        let (holds, held) = oneshot::channel();
        let holder = spawn_blocking({
            let (scheduler, project) = (scheduler.clone(), project.clone());
            move || {
                let recorded = scheduler.0.stores.subscribe();
                let signal = recorded.borrow();
                holds.send(()).unwrap();
                // The signal of any other event would hold the run before Error.
                wait_until(Duration::from_secs(60), || {
                    match store.task(id).unwrap().state {
                        TaskState::Error => Ok(()),
                        state => Err((state, format!("{:?}", store.events(id).unwrap().last()))),
                    }
                });
                let asked = spawn_blocking({
                    let scheduler = scheduler.clone();
                    move || ask(&scheduler, &project, id)
                });
                block_until("the request waits for the earlier run", || {
                    scheduler.0.ended.receiver_count() == 1
                });
                drop(signal);
                asked
            }
        });
        held.await.unwrap();
        scheduler.interrupt_active(project.clone(), id).unwrap();
        let mut asked = holder.await.unwrap();

        let Ok(again) = timeout(Duration::from_secs(60), &mut asked).await else {
            // Lets the request end, because the test cannot end before it.
            drop(scheduler.close());
            scheduler.0.ended.send_replace(());
            panic!("the request and the earlier run wait for each other");
        };
        assert_eq!(again.unwrap().unwrap().state, started);
        scheduler.stop(&project, id).await.unwrap();
    }
}
