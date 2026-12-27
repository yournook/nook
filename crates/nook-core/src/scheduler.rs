//! Starting tasks within the limits that the user has set.
//!
//! At most `max_parallel` tasks of a project are active, that is Preparing,
//! Running, or Verifying. The rest wait in Queued and start in the order that
//! [`crate::queue`] says. A conversation takes no slot and waits for none, because the user is
//! there. A task that needs others waits in Waiting until they are done, see
//! [`crate::dependency`], and is queued then. The event store is the only record of all
//! this, so a restarted daemon goes on from it.
//!
//! Other limits hold a task back although a slot is free, see [`crate::hold`]. One of them
//! counts over all projects, which share the slots as `share.rs` says.
//!
//! When a task ends or is approved, the scheduler starts queued tasks until one of the limits
//! is reached again. They are read from both `nook.toml` files each time, so a
//! change takes effect without a restart. After a lower limit, the tasks that run go on,
//! and none starts until there are fewer. In a project that the user stopped, none starts at
//! all, see [`crate::stop`].
//!
//! At most one exclusive check runs at a time, over the tasks of every project. The
//! others wait in the order in which they got there, see [`crate::exclusive`], and
//! their tasks keep their slots.
//!
//! A client can wait until a task has ended and can interrupt one. The state in
//! the event store decides both; the scheduler only wakes the waiting clients
//! and passes the interruption to the step that runs.
//!
//! A task that failed can start again by itself, see `next_start.rs`. The checks that an earlier
//! daemon left run again, see `check_again.rs`.
//!
//! A task that has passed is pushed and gets its pull request, see `push.rs`. The pull
//! requests of the tasks are followed on GitHub, see `follow.rs`, and merged or closed there
//! when the user says so, see `end.rs`.
//!
//! The event store can fail for a while, for example on a full disk. The end of
//! a task and the start of the next one are then tried again until the store
//! works, and a waiting client keeps waiting.

mod account;
mod agreement;
mod behind;
mod check_again;
mod clean;
mod close;
mod conversation;
mod decision;
mod disk;
mod end;
mod fix;
mod follow;
mod groups;
mod interrupt;
mod issue;
mod issue_report;
mod leftovers;
mod limit_wait;
mod next_start;
mod note_issue;
mod old_git;
mod plan_issues;
mod project;
mod projects;
mod prompt;
mod pull_request;
mod push;
mod queue;
mod recheck;
mod reclaim;
mod request;
mod rerun;
mod restart;
mod resume;
mod retry;
mod room;
mod run_again;
mod run_all;
mod session;
mod share;
mod status;
mod stop;
mod subscription;
mod task_log;
mod task_text;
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
use crate::account::Accounts;
use crate::changes;
use crate::config::LoadedConfig;
use crate::environment::Environment;
use crate::error::describe;
use crate::event::StateChanged;
use crate::exclusive::Line;
use crate::lock::ProjectLock;
use crate::operation::{Answer, Hooks, Message, Said};
use crate::paths::NookDir;
use crate::project::{Project, ProjectName, Registry};
use crate::recovery::record_kept_end;
use crate::store::{EventStore, Stores};
use crate::supervisor::Supervisor;
use crate::task::{Task, TaskId, TaskState};
use crate::task_dir;
use crate::task_run::{TaskRun, with_store};
use crate::terminal::{self, Host, Terminal};
use crate::transition::Trigger;

pub(crate) use disk::{Measures, moves_worktree};
pub(crate) use follow::INTERVAL as FOLLOW_INTERVAL;
pub use groups::ProjectsWatcher;
use pull_request::Pushing;
pub use request::{NewTask, Work};
pub(crate) use room::Held;
use room::Short;
pub use run_all::{Field, Mistake, Needed, PlannedTask, RequestedTask};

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
    /// Says with which account an agent works.
    accounts: Accounts,
    /// The tasks that are running, or `None` once closed. Locked while a task
    /// is started, so that no task becomes active after the close.
    running: Mutex<Option<Running>>,
    /// Changes whenever a task has ended.
    ended: watch::Sender<()>,
    /// Changes whenever a client has changed the projects or their groups.
    projects_changed: watch::Sender<()>,
    /// The event stores, which signal every event recorded in any project.
    stores: Stores,
    /// Wakes the one that follows the pull requests and the issues, after a push and after a
    /// person agreed to an issue.
    pushed: Notify,
    /// Wakes the one that pushes the tasks: one may have passed, or a push is over.
    to_push: Notify,
    /// Wakes the one that starts tasks by itself: one may have failed, or a project started.
    to_start: Notify,
    /// Wakes the one that looks for what tasks left behind, after a task was closed.
    closed: Notify,
    /// What the machine lacks for the tasks that wait. What is said of the queued ones changes only
    /// while `running` is locked.
    held: watch::Sender<Held>,
    /// Tells that the daemon is to start again once nothing is active.
    restart: Notify,
    /// Locked while the issues of a project are read and its tasks follow them, so that a
    /// client and the one that follows GitHub do not make two tasks of one issue.
    issues: Mutex<()>,
    /// Which tasks have the ends of their failed checks read from GitHub, and how often that
    /// was tried.
    job_ends: Mutex<rerun::Reading>,
    /// Which answers of GitHub about pull requests were taken in.
    questions: Mutex<follow::Questions>,
    /// What the worktrees took on the disk last.
    measures: watch::Sender<Measures>,
    /// Wakes the one that measures them, after Nook has changed one without a run.
    changed_by_nook: Notify,
    /// What was added up of them last, for all who want to know.
    added: disk::AllAdded,
    #[cfg(test)]
    times_added: std::sync::atomic::AtomicUsize,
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
    /// The projects that have started a task in a slot, the last one at the end.
    turns: Vec<ProjectName>,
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
    /// Whether the run counts for the limits of tasks that run at once, which that of a
    /// conversation does not.
    takes_slot: bool,
    /// Counts the run as one that works, see [`crate::room`].
    _work: crate::room::Work,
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
    /// Runs `task`, which is Preparing, Running for a conversation, or Verifying for its checks
    /// alone, on `scheduler` with `loaded`, the project and its configuration as they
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
            takes_slot: task.takes_slot(),
            _work: scheduler.0.supervisor.room().work(),
        };
        if controls.takes_slot {
            self.took_turn(project);
        }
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
            accounts: Accounts::new(nook.clone(), environment.clone()),
            stores,
            nook,
            supervisor,
            environment,
            line: Line::default(),
            running: Mutex::new(Some(Running::default())),
            ended: watch::Sender::new(()),
            projects_changed: watch::Sender::new(()),
            pushed: Notify::new(),
            to_push: Notify::new(),
            to_start: Notify::new(),
            closed: Notify::new(),
            held: watch::Sender::default(),
            restart: Notify::new(),
            issues: Mutex::new(()),
            job_ends: Mutex::default(),
            questions: Mutex::default(),
            measures: watch::Sender::default(),
            changed_by_nook: Notify::new(),
            added: disk::AllAdded::default(),
            #[cfg(test)]
            times_added: std::sync::atomic::AtomicUsize::default(),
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

    /// Keeps and answers what an agent says, as [`Hooks::hear`] does. One that is about to end
    /// can wait for the answer as long as its gates take, see [`crate::during`].
    pub(crate) async fn hear_agent(
        &self,
        secret: String,
        mut message: Message,
    ) -> Result<Answer, Error> {
        let of_the_run = secret.clone();
        let ends = match &mut message.said {
            Said::Ends { last_message } => Some(last_message.take()),
            _ => None,
        };
        let answer = self.blocking(move |this| this.hooks().hear(&secret, message));
        let answer = answer.await?;
        if let Some(last_message) = ends {
            return Ok(self.hooks().before_end(&of_the_run, last_message).await);
        }
        Ok(answer)
    }

    /// Starts `task`, which was just recorded, unless it has to wait. `loaded` is as for
    /// [`Running::start`], and `short` as for [`Running::limits`]. Returns it [`as_requested`].
    fn start_requested(
        &self,
        running: &mut Running,
        store: &mut EventStore,
        project: &ProjectName,
        (loaded, short): (&(Project, LoadedConfig), &Short),
        task: Task,
    ) -> Task {
        if !task.state.is_pending() {
            running.start(self, project, task.clone(), loaded);
        }
        // Usually there is nothing to start. There is if a limit was raised or could not be
        // read earlier, and the new task may then start too, or if the task was one of too
        // many in Needs review.
        let current = self
            .fill(running, store, project, (loaded, short))
            .and_then(|()| as_requested(store, &task));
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
        self.until_ended(project, id, self.0.ended.subscribe())
            .await
    }

    /// Like [`wait`](Self::wait), but looks at the task only each time that `news` says something.
    async fn until_ended(
        &self,
        project: &ProjectName,
        id: TaskId,
        mut news: watch::Receiver<()>,
    ) -> Result<Task, Error> {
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
            news.changed()
                .await
                .expect("the scheduler keeps the sender");
        }
    }

    /// Tells those who wait that a task may have ended, and starts queued tasks,
    /// because a slot may have become free during the pause, or one task fewer needs review.
    /// An update before a push may have waited for that too.
    ///
    /// What the task left behind is looked for only if `is_closed`. That takes a while, and a
    /// merged task that cannot be closed is tried again every minute.
    fn after_closing(&self, project: &ProjectName, is_closed: bool) {
        self.0.ended.send_replace(());
        self.0.to_push.notify_one();
        if is_closed {
            self.0.closed.notify_one();
        }
        self.start_queued_of_now(project);
    }

    /// Takes the project lock once the run of task `id` that ended is over, and returns
    /// it with what `check` returns under it.
    ///
    /// `check` refuses a task that has not ended. It is asked before the wait, so that a
    /// refusal does not wait, and again after it, because another request may have
    /// taken the lock first. Fails with [`Error::RunNotOver`] instead of waiting unless it `waits`.
    ///
    /// The caller must not hold `running`.
    fn lock_when_over<T>(
        &self,
        project: &ProjectName,
        id: TaskId,
        waits: bool,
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
            if !waits {
                return Err(Error::RunNotOver { id });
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
        // A dropped task that was retried can have been dropped again. Nobody can go on with it
        // before the controls are gone.
        let id = task.id;
        let state = self.with_store(&project, move |store| Ok(store.task(id)?.state));
        let is_closed = state.await.is_ok_and(TaskState::is_closed);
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
        if is_closed {
            self.0.closed.notify_one();
        }
        self.0.ended.send_replace(());
        self.0.to_push.notify_one();
        self.0.to_start.notify_one();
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
        config: (Project, LoadedConfig),
        interrupted: &watch::Receiver<bool>,
        (host, changes): (Host, changes::Shared),
    ) -> Result<(), Error> {
        // Left here if the agent is never started, so that the session ends for the
        // clients only after the error is recorded.
        let mut host = Some(host);
        let session = (&mut host, &changes);
        let git_dir = config.0.git_dir.clone();
        let Err(error) = self
            .run_steps(project, task, config, interrupted, session)
            .await
        else {
            return Ok(());
        };
        let (project, id, reason) = (project.clone(), task.id, describe(&error));
        // Only a step that waited for the start of its project leaves this to be recorded here.
        let by_user = matches!(error, Error::Interrupted { .. });
        self.until_store_works(id, "could not record how the task ended", move |this| {
            let mut store = this.open_store(&project)?;
            let task = store.task(id)?;
            // The reason of the store says nothing about an agent that had ended before.
            if record_kept_end(&this.0.nook, &project, &git_dir, &mut store, &task)? {
                return Ok(());
            }
            this.record_error(&project, id, reason.clone(), by_user)
        })
        .await
    }

    /// Takes `task` through its steps, with what this scheduler has for them.
    async fn run_steps(
        &self,
        project: &ProjectName,
        task: &Task,
        (registered, loaded): (Project, LoadedConfig),
        interrupted: &watch::Receiver<bool>,
        (host, changes): (&mut Option<Host>, &changes::Shared),
    ) -> Result<(), Error> {
        let mut store = self.open_store(project)?;
        let Inner {
            nook,
            stores,
            supervisor,
            environment,
            line,
            hooks,
            accounts,
            ..
        } = &*self.0;
        let temporary = task_dir::create(nook, project, task.id)?;
        let run = TaskRun {
            nook,
            stores,
            supervisor,
            line,
            hooks,
            accounts,
            interrupted,
            project,
            git_dir: registered.git_dir,
            environment: { environment.with_overrides(&loaded.config.env) }
                .with_temporary(temporary),
            daemon_environment: environment,
            loaded,
        };
        run.run(&mut store, task, host, changes).await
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

    /// Moves the task to Error because of `reason`, unless it is not active. `by_user` is
    /// whether the user interrupted it.
    fn record_error(
        &self,
        project: &ProjectName,
        id: TaskId,
        reason: String,
        by_user: bool,
    ) -> Result<(), Error> {
        let mut store = self.open_store(project)?;
        let Task { state, runs, .. } = store.task(id)?;
        let trigger = match state {
            _ if by_user && state.is_active() => Trigger::Interrupted,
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
        let logs = crate::task_log::run_dir(&self.0.nook.task_logs(project, id), runs);
        let change = StateChanged::new(state, trigger, reason)?.out_of_sight(&logs);
        store.change_state(id, store.end_of_start(id, change)?)?;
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

/// The answer to whoever requested `task`. One that waited can have started by now. One that started
/// at once is as it was then, because its first reason can have a warning for the person, and the
/// next one takes its place at any moment.
fn as_requested(store: &EventStore, task: &Task) -> Result<Task, Error> {
    if task.state.is_pending() {
        store.task(task.id)
    } else {
        Ok(task.clone())
    }
}

#[cfg(test)]
mod exclusive_tests;

#[cfg(test)]
mod fixture;

#[cfg(test)]
mod lost_conversation_tests;

#[cfg(test)]
mod restarted_checks_tests;

#[cfg(test)]
mod stopped_meanwhile_tests;

#[cfg(test)]
mod stopped_on_purpose_tests;

#[cfg(test)]
mod rules;

#[cfg(test)]
mod tests {
    use std::fs;
    use std::num::NonZeroUsize;
    use std::thread;
    use std::time::Duration;

    use nook_test_support::{run_until_stopped, wait_until};
    use tokio::sync::oneshot;
    use tokio::task::spawn_blocking;
    use tokio::time::{resume, timeout};

    use super::fixture::{App, DO_NOTHING};
    use super::{STORE_RETRY, Scheduler};
    use crate::Error;
    use crate::branch::BranchName;
    use crate::config::load_project;
    use crate::event::{Event, TaskCreated};
    use crate::hold::Limits;
    use crate::lock::ProjectLock;
    use crate::operation::log;
    use crate::paths::NookDir;
    use crate::project::ProjectName;
    use crate::store::fixture::{change, created};
    use crate::task::{Task, TaskId, TaskState};

    /// The paused clock moves on only when every task is idle and no blocking
    /// work runs. The timeout therefore passes exactly when both the scheduler
    /// and the waiting client have met the broken store and wait to try again.
    #[tokio::test(start_paused = true)]
    async fn a_task_whose_store_cannot_be_opened_ends_once_it_can() {
        let app = App::new(&format!("max_parallel = 1\n{DO_NOTHING}"));
        let (scheduler, project, nook) = (&app.scheduler, &app.project, &app.nook);
        let mut store = app.open_store();
        let mut request = || {
            let limits = Limits::new(NonZeroUsize::MIN);
            let created = store.request_task(&limits, false, &[], &[], |id, trigger, _| {
                let branch = BranchName::for_task(id);
                let worktree = nook.task_worktree(project, &branch);
                let branch = branch.as_str().to_owned();
                let created = TaskCreated::new(trigger, branch, worktree, "requested".to_owned())?;
                let created = created.with_agent("fake".to_owned());
                Ok(created.with_prompt("a prompt".to_owned()))
            });
            created.unwrap()
        };
        let (first, second) = (request(), request());
        let loaded = load_project(nook, project).unwrap();

        // A file where the directory of the database should be.
        let dir = nook.project_dir(project);
        let aside = app.home.path().join("aside");
        fs::rename(&dir, &aside).unwrap();
        fs::write(&dir, "").unwrap();
        let id = first.id;
        let running = scheduler.running().as_mut().map(|running| {
            running.start(scheduler, project, first, &loaded);
        });
        assert!(running.is_some(), "the scheduler is open");
        let early = timeout(STORE_RETRY / 2, scheduler.wait(project, id)).await;
        assert!(early.is_err(), "the client should still wait: {early:?}");

        fs::remove_file(&dir).unwrap();
        fs::rename(&aside, &dir).unwrap();
        resume();

        let first = scheduler.wait(project, id).await.unwrap();
        assert_eq!(first.state, TaskState::Error);
        assert!(first.reason.contains("could not create"), "{first:?}");
        let second = scheduler.wait(project, second.id).await.unwrap();
        assert_eq!(second.state, TaskState::NeedsReview, "{second:?}");
    }

    #[tokio::test]
    async fn an_error_of_nook_leaves_in_doubt_what_an_agent_got_that_told_of_nothing() {
        let app = App::new(DO_NOTHING);
        let mut store = app.open_store();
        let task = store.create_task(|_| created("nook/1")).unwrap();
        let ready = change(TaskState::Preparing, TaskState::Running, "ready");
        store.change_state(task.id, ready).unwrap();
        let logs = app.nook.task_logs(&app.project, task.id);
        fs::create_dir_all(&logs).unwrap();
        fs::write(log::path(&logs), "").unwrap();

        let reason = "the disk is full".to_owned();
        let recorded = app
            .scheduler
            .record_error(&app.project, task.id, reason, false);

        recorded.unwrap();
        let last = store.events(task.id).unwrap().pop().unwrap().event;
        let Event::StateChanged(change) = last else {
            panic!("{last:?}");
        };
        assert_eq!(change.to, TaskState::Error);
        assert!(change.agent_in_doubt);
    }

    /// Asks for another run of `kind` of a Failed task of the project `app`. The request reads
    /// the configuration and then waits for `running`, and `meanwhile` happens then. Returns
    /// what the request answered, and the state of the task after it.
    async fn another_run_while(
        kind: &str,
        meanwhile: impl FnOnce(&NookDir, &ProjectName, &mut Option<super::Running>),
    ) -> (Result<Task, Error>, TaskState) {
        let app = App::new(
            "[[agent]]\nname = \"fake\"\ncommand = \"true\"\nargs = [\"{prompt}\"]\n\
             interactive_args = [\"{prompt}\"]\n\
             [[gate]]\nname = \"test\"\ncommand = \"false\"\n",
        );
        let (scheduler, project) = (&app.scheduler, &app.project);
        let id = app.request().await;
        let task = scheduler.wait(project, id).await.unwrap();
        assert_eq!(task.state, TaskState::Failed, "{task:?}");
        block_until("the run is over", || {
            scheduler.is_over(project, id).unwrap()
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
        let lock = app.nook.project_lock(project);
        block_until("the run holds the project lock", || {
            ProjectLock::try_acquire(&lock).unwrap().is_none()
        });
        meanwhile(&app.nook, project, &mut held);
        drop(held);
        let asked = asked.join().unwrap();
        (asked, app.open_store().task(id).unwrap().state)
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
        let app = App::new("[[agent]]\nname = \"fake\"\ncommand = \"true\"\n");
        drop(app.scheduler.close());

        let request = app.scheduler.request(app.new_task());

        assert_eq!(
            request.await.unwrap_err().to_string(),
            "the daemon is stopping and accepts no new processes"
        );
        assert_eq!(app.open_store().tasks().unwrap(), []);
    }

    /// A daemon that runs tasks all day keeps only the runs that may still go on.
    #[tokio::test]
    async fn the_runs_that_are_over_are_not_kept() {
        let app = App::new(DO_NOTHING);
        let (scheduler, project) = (&app.scheduler, &app.project);
        for _ in 0..4 {
            let id = app.request().await;
            scheduler.wait(project, id).await.unwrap();
            block_until("the run is over", || {
                scheduler.is_over(project, id).unwrap()
            });
        }

        let kept = scheduler.running().as_ref().unwrap().tasks.len();
        assert!(kept <= 2, "{kept} runs are kept");
    }

    /// Blocks until `is_so`, and panics if that takes too long.
    #[track_caller]
    fn block_until(what: &str, is_so: impl Fn() -> bool) {
        wait_until(Duration::from_secs(60), || {
            if is_so() { Ok(()) } else { Err(what) }
        });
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
        let app = App::new(&format!(
            "[[agent]]\nname = \"fake\"\ncommand = \"/bin/sh\"\n\
             args = [\"-c\", \"{agent}\", \"{{prompt}}\"]\n\
             interactive_args = [\"-c\", \"{agent}\", \"{{prompt}}\"]\n\
             [[gate]]\nname = \"test\"\ncommand = \"{gate}\"\n"
        ));
        let (scheduler, project) = (&app.scheduler, &app.project);
        let store = app.open_store();
        let mut recorded = scheduler.0.stores.subscribe();
        let id = app.request().await;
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
        scheduler.stop(project, id).await.unwrap();
    }
}
