//! Starting tasks within the limits that the user has set.
//!
//! The event store is the only record of all this, so a restarted daemon goes on from it. The
//! scheduler only wakes the waiting clients and passes an interruption to the step that runs. If
//! the store fails for a while, for example on a full disk, the end of a task and the start of the
//! next one are tried again until it works.
//!
//! The limits are read from both `nook.toml` files each time, so a change takes effect without a
//! restart. A conversation takes no slot and waits for none, because the user is there. At most one
//! exclusive check runs at a time, over the tasks of every project, and the tasks of the others
//! keep their slots.

use std::collections::{HashMap, HashSet};
use std::panic::resume_unwind;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicU64;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use nook_protocol::event::{StartedBy, StateChanged};
use tokio::sync::{Notify, OwnedMutexGuard, watch};
use tokio::task::{JoinSet, spawn_blocking};
use tokio::time::sleep;

use crate::Error;
use crate::records::config::LoadedConfig;
use crate::records::store::{EventStore, Stores};
use crate::records::task::{Task, TaskId, TaskState};
use crate::records::transition::Trigger;
use crate::records::transition::out_of_sight;
use crate::repository::changes;
use crate::repository::project::{Project, ProjectName, Registry};
use crate::run::account::Accounts;
use crate::run::interruption::Interruption;
use crate::run::lead::Leads;
use crate::run::operation::Hooks;
use crate::run::recovery::record_kept_end;
use crate::run::shell::Terminals;
use crate::run::task_run::{TaskRun, with_store};
use crate::run::terminal::{self, Host, Terminal};
use crate::system::environment::Environment;
use crate::system::error::describe;
use crate::system::exclusive::Line;
use crate::system::lock::ProjectLock;
use crate::system::paths::NookDir;
use crate::system::spawn::Quick;
use crate::system::supervisor::Supervisor;
use crate::system::task_dir;

pub use nook_protocol::scheduler::*;

pub(crate) use base::look::Look;
pub(crate) use follow::{INTERVAL as FOLLOW_INTERVAL, Unclosed, Unmerged};
pub use groups::ProjectsWatcher;
use pull_request::Pushing;
pub(crate) use room::Held;
use room::Short;
pub(crate) use update::ensure_updatable;

mod account;
mod agreement;
mod base;
mod by_hand;
mod check_again;
mod clean;
mod close;
mod conversation;
mod count_left;
mod decision;
mod end;
mod fix;
mod follow;
mod gates;
mod groups;
mod hold_merge;
mod interrupt;
mod issue;
mod issue_report;
mod lead;
mod leftovers;
mod limit_wait;
mod look_again;
mod next_start;
mod note_issue;
mod old_git;
mod open_terminal;
mod passed_over;
mod project;
mod projects;
mod prompt;
mod pull_request;
mod push;
mod queue;
mod recheck;
mod reclaim;
pub mod request;
mod restart;
mod resume;
mod retry;
mod room;
mod run_again;
mod session;
mod share;
mod status;
mod stop;
mod subscription;
mod task_log;
mod task_text;
mod timeline;
mod unclear;
mod update;

const STORE_RETRY: Duration = Duration::from_secs(1);

/// It acts for a person, or [for a lead](Self::for_a_lead).
#[derive(Debug, Clone)]
pub struct Scheduler(Arc<Inner>, StartedBy);

#[derive(Debug)]
struct Inner {
    nook: NookDir,
    supervisor: Arc<Supervisor>,
    environment: Environment,
    line: Line,
    hooks: Hooks,
    accounts: Accounts,
    /// `None` once closed. Locked while a task is started, so that no task becomes active after the
    /// close.
    running: Mutex<Option<Running>>,
    leads: Leads,
    terminals: Arc<Terminals>,
    terminals_changed: watch::Sender<()>,
    /// How often the terminals of paired devices were closed.
    devices_closed: AtomicU64,
    ended: watch::Sender<()>,
    projects_changed: watch::Sender<()>,
    stores: Stores,
    looks: Mutex<by_hand::Looks>,
    /// Wakes the loop that follows the pull requests and the issues.
    pushed: Notify,
    to_push: Notify,
    to_start: Notify,
    closed: Notify,
    /// Locked while worktrees of closed tasks are deleted.
    deleting: Mutex<()>,
    /// What it says of the queued tasks changes only while `running` is locked.
    held: watch::Sender<Held>,
    /// Who wants one.
    restart: watch::Sender<Option<StartedBy>>,
    /// Locked while the issues of a project are read, so that a client and the loop that follows
    /// GitHub do not make two tasks of one issue.
    issues: Mutex<HashMap<ProjectName, Arc<tokio::sync::Mutex<()>>>>,
    questions: Mutex<follow::Questions>,
    /// What GitHub is asked about the base branch of each project at the moment.
    asking: Mutex<HashMap<ProjectName, base::Question>>,
    /// The turn of each project to move its base branch.
    updating: Mutex<HashMap<ProjectName, Arc<tokio::sync::Mutex<()>>>>,
    base_changed: watch::Sender<()>,
    base_looks: Mutex<base::look::Looks>,
    unclosed: watch::Sender<Unclosed>,
    unmerged: watch::Sender<Unmerged>,
    /// Why nobody can tell whether a project has tasks, see `unclear.rs`.
    unclear: Mutex<HashMap<ProjectName, String>>,
    passed_over: passed_over::PassedOver,
}

#[derive(Debug, Default)]
struct Running {
    tasks: JoinSet<()>,
    controls: HashMap<(ProjectName, TaskId), Controls>,
    /// No queued task of a project in here starts, because the clean or drop that is going on may
    /// remove its worktree.
    closing: Vec<ProjectName>,
    /// Keeps two requests from opening a pull request for the same task.
    pushing: HashSet<(ProjectName, TaskId)>,
    /// The projects that have started a task in a slot, the last one at the end.
    turns: Vec<ProjectName>,
}

#[derive(Debug)]
struct Controls {
    interruption: Interruption,
    /// The terminal is never used if the task is not interactive.
    terminal: Terminal,
    changes: changes::Shared,
    /// `false` for a conversation.
    takes_slot: bool,
    _work: crate::system::room::Work,
}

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
    /// `task` is Preparing, Running for a conversation, or Verifying for its checks alone.
    fn start(
        &mut self,
        scheduler: &Scheduler,
        project: &ProjectName,
        task: Task,
        loaded: &(Project, LoadedConfig),
    ) {
        if task.takes_slot() {
            self.took_turn(project);
        }
        let (interruption, session) = self.control(scheduler, project, &task);
        let git_dir = loaded.0.git_dir.clone();
        let run = scheduler
            .clone()
            .run(project.clone(), task, git_dir, interruption, session);
        // A run that is over is kept until it is taken out.
        while self.tasks.try_join_next().is_some() {}
        self.tasks.spawn(run);
    }

    fn control(
        &mut self,
        scheduler: &Scheduler,
        project: &ProjectName,
        task: &Task,
    ) -> (Interruption, (Host, changes::Shared)) {
        let interruption = Interruption::default();
        let (host, terminal) = terminal::channel();
        let changes = changes::Shared::default();
        let controls = Controls {
            interruption: interruption.clone(),
            terminal,
            changes: changes.clone(),
            takes_slot: task.takes_slot(),
            _work: scheduler.0.supervisor.room().work(),
        };
        self.controls.insert((project.clone(), task.id), controls);
        (interruption, (host, changes))
    }
}

impl Scheduler {
    #[must_use]
    pub fn new(nook: NookDir, supervisor: Arc<Supervisor>, environment: Environment) -> Self {
        let stores = Stores::new(nook.clone());
        let inner = Arc::new(Inner {
            hooks: Hooks::new(&nook, stores.clone()),
            accounts: Accounts::new(nook.clone(), environment.clone()),
            stores,
            nook,
            supervisor,
            environment,
            line: Line::default(),
            running: Mutex::new(Some(Running::default())),
            leads: Leads::default(),
            terminals: Arc::default(),
            terminals_changed: watch::Sender::default(),
            devices_closed: AtomicU64::default(),
            ended: watch::Sender::new(()),
            projects_changed: watch::Sender::new(()),
            looks: Mutex::default(),
            pushed: Notify::new(),
            to_push: Notify::new(),
            to_start: Notify::new(),
            closed: Notify::new(),
            deleting: Mutex::new(()),
            held: watch::Sender::default(),
            restart: watch::Sender::default(),
            issues: Mutex::default(),
            questions: Mutex::default(),
            asking: Mutex::default(),
            updating: Mutex::default(),
            base_changed: watch::Sender::default(),
            base_looks: Mutex::default(),
            unclosed: watch::Sender::default(),
            unmerged: watch::Sender::default(),
            unclear: Mutex::default(),
            passed_over: passed_over::PassedOver::default(),
        });
        Self(inner, StartedBy::Person)
    }

    /// What this one is asked for is from a lead. So a text that it gives to a task keeps Nook from
    /// merging that by itself, see [`HoldBy::Nobody`](nook_protocol::event::HoldBy::Nobody).
    pub(crate) fn for_a_lead(&self) -> Self {
        Self(Arc::clone(&self.0), StartedBy::Lead)
    }

    fn is_for_a_lead(&self) -> bool {
        self.1 == StartedBy::Lead
    }

    pub(crate) fn stores(&self) -> &Stores {
        &self.0.stores
    }

    pub(crate) fn hooks(&self) -> &Hooks {
        &self.0.hooks
    }

    pub(crate) fn supervisor(&self) -> &Supervisor {
        &self.0.supervisor
    }

    /// Returns the task [`as_requested`].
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
        // There is something to start if a limit was raised or could not be read earlier, and the
        // new task may then start too, or if the task was one of too many in Needs review.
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

    /// Keeps waiting while the event store cannot be read. When this returns, it is recorded where
    /// the run left the branch, so a commit that somebody makes then is not taken for one of the
    /// run.
    pub async fn wait(&self, project: &ProjectName, id: TaskId) -> Result<Task, Error> {
        Registry::load(&self.0.nook)?.find_by_name(project)?;
        // Subscribed before the state is read, so that no end is missed.
        let mut ended = self.0.ended.subscribe();
        let task = self.until_ended(project, id, ended.clone()).await?;
        while !self.is_over(project, id).unwrap_or(true) {
            let read = self.with_store(project, move |store| store.task(id)).await;
            // Another run has begun.
            if read.is_ok_and(|now| now.state_event != task.state_event) {
                break;
            }
            ended
                .changed()
                .await
                .expect("the scheduler keeps the sender");
        }
        Ok(task)
    }

    /// Looks at the task only each time that `news` says something.
    async fn until_ended(
        &self,
        project: &ProjectName,
        id: TaskId,
        news: watch::Receiver<()>,
    ) -> Result<Task, Error> {
        let task = self
            .read_awaited(project, id, move |store| store.task(id))
            .await?;
        if task.state.is_finished() {
            return Ok(task);
        }
        self.first_end(project, id, task.state_event, news).await
    }

    /// Nook can have started the task again by the time that this looks for its end.
    async fn first_end(
        &self,
        project: &ProjectName,
        id: TaskId,
        seq: u64,
        mut news: watch::Receiver<()>,
    ) -> Result<Task, Error> {
        loop {
            let end = self
                .read_awaited(project, id, move |store| store.first_end(id, seq))
                .await?;
            if let Some(task) = end {
                return Ok(task);
            }
            news.changed()
                .await
                .expect("the scheduler keeps the sender");
        }
    }

    async fn read_awaited<T: Send + 'static>(
        &self,
        project: &ProjectName,
        id: TaskId,
        read: impl Fn(&EventStore) -> Result<T, Error> + Clone + Send + 'static,
    ) -> Result<T, Error> {
        let name = project.clone();
        let failure = "could not read a task that a client waits for";
        self.until_store_works(id, failure, move |this| read(&this.open_store(&name)?))
            .await
    }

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

    /// `check` refuses a task that has not ended. It is asked before the wait, so that a refusal
    /// does not wait, and again after it, because another request may have taken the lock first.
    /// Fails with [`Error::RunNotOver`] instead of waiting unless it `waits`.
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

    /// Waits until the run has let go of everything: its interrupt, which is removed after the end
    /// is recorded, and its index, which is deleted when its Git is dropped.
    ///
    /// The caller must not hold `running`, nor the project lock, which the run takes after its end
    /// is recorded.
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

    async fn run(
        self,
        project: ProjectName,
        task: Task,
        git_dir: PathBuf,
        interruption: Interruption,
        session: (Host, changes::Shared),
    ) {
        tracing::info!(project = project.as_str(), task = %task.id, "started the task");
        // The future of a whole run is large.
        let runs = Box::pin(self.run_to_end(&project, &task, &git_dir, &interruption, session));
        if let Err(error) = runs.await {
            tracing::error!(
                project = project.as_str(),
                task = %task.id,
                error = describe(&error),
                "could not record how the task ended"
            );
        }
        self.note_where_it_left(&project, &git_dir, task.id).await;
        // A dropped task that was retried can have been dropped again. Nobody can go on with it
        // before the controls are gone.
        let id = task.id;
        let state = self.with_store(&project, move |store| Ok(store.task(id)?.state));
        let is_closed = state.await.is_ok_and(TaskState::is_closed);
        if let Some(running) = self.running().as_mut() {
            let key = (project.clone(), task.id);
            // A task that waits again because of a conflict can run again before this, with
            // controls of its own.
            let is_of_this_run = |it: &Controls| it.interruption.is_of_same_run(&interruption);
            if running.controls.get(&key).is_some_and(is_of_this_run) {
                running.controls.remove(&key);
            }
        }
        self.look_at_gates_after(&project).await;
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

    /// If the event store fails, this takes until the store works again.
    async fn run_to_end(
        &self,
        project: &ProjectName,
        task: &Task,
        git_dir: &Path,
        interruption: &Interruption,
        (host, changes): (Host, changes::Shared),
    ) -> Result<(), Error> {
        // Left here if the agent is never started, so that the session ends for the
        // clients only after the error is recorded.
        let mut host = Some(host);
        let session = (&mut host, &changes);
        let git_dir = git_dir.to_owned();
        let Err(error) = self.run_steps(project, task, interruption, session).await else {
            return Ok(());
        };
        let id = task.id;
        let failure = "could not record how the task ended";
        let recorded = self.until_store_works(id, failure, {
            let project = project.clone();
            move |this| {
                let mut store = this.open_store(&project)?;
                let task = store.task(id)?;
                // The reason of the store says nothing about an agent that had ended before.
                let environment = &this.0.environment;
                record_kept_end(
                    &this.0.nook,
                    &project,
                    &git_dir,
                    &mut store,
                    &task,
                    environment,
                )
            }
        });
        let (is_recorded, uncounted) = recorded.await?;
        self.count_left(uncounted).await;
        if is_recorded {
            return Ok(());
        }
        self.end_with_error((project, id), &error, failure).await
    }

    /// If the end cannot be recorded, the log says `failure`, and this tries it until the store
    /// works.
    async fn end_with_error(
        &self,
        (project, id): (&ProjectName, TaskId),
        error: &Error,
        failure: &str,
    ) -> Result<(), Error> {
        let (project, reason) = (project.clone(), describe(error));
        tracing::info!(%project, task = %id, reason, "the run ended with an error");
        // Only a step that waited for the start of its project leaves this to be recorded here.
        let by_user = matches!(error, Error::Interrupted { .. });
        self.until_store_works(id, failure, move |this| {
            this.record_error(&project, id, reason.clone(), by_user)
        })
        .await
    }

    async fn run_steps(
        &self,
        project: &ProjectName,
        task: &Task,
        interruption: &Interruption,
        (host, changes): (&mut Option<Host>, &changes::Shared),
    ) -> Result<(), Error> {
        // First, because without it nothing else can be found out either.
        let mut store = self.open_store(project)?;
        let settings = self.settings_of_run(project, task, interruption);
        let ((registered, loaded), asked) = settings.await?;
        let Inner {
            nook,
            stores,
            supervisor,
            environment,
            line,
            hooks,
            accounts,
            terminals,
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
            terminals,
            interruption,
            project,
            git_dir: registered.git_dir,
            environment: { environment.with_overrides(&loaded.config.env) }
                .with_temporary(temporary),
            daemon_environment: environment,
            loaded,
            asked,
        };
        run.run(&mut store, task, host, changes).await
    }

    pub(crate) async fn with_store<T: Send + 'static>(
        &self,
        project: &ProjectName,
        work: impl FnOnce(&EventStore) -> Result<T, Error> + Send + 'static,
    ) -> Result<T, Error> {
        with_store(&self.0.stores, project, |store| work(store)).await
    }

    /// A panic of `work` goes on in the caller.
    pub(crate) async fn blocking<T: Send + 'static>(
        &self,
        work: impl FnOnce(&Self) -> T + Send + 'static,
    ) -> T {
        let this = self.clone();
        let done = spawn_blocking(move || work(&this)).await;
        done.unwrap_or_else(|error| resume_unwind(error.into_panic()))
    }

    fn follow_issues_alone(&self, project: &ProjectName) -> OwnedMutexGuard<()> {
        let mut locks = self.0.issues.lock().unwrap_or_else(PoisonError::into_inner);
        let lock = Arc::clone(locks.entry(project.clone()).or_default());
        drop(locks);
        lock.blocking_lock_owned()
    }

    /// Without a database, the store is empty and only to be read. What can come before the first
    /// task asks [`Stores::create`].
    fn open_store(&self, project: &ProjectName) -> Result<EventStore, Error> {
        self.0.stores.open(project)
    }

    /// `by_user` is whether the user interrupted it.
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
        if let Err(error) = store.record_missed_start(id) {
            tracing::error!(task = %id, %error, "could not record that the agent ran");
        }
        let logs = crate::records::task_log::run_dir(&self.0.nook.task_logs(project, id), runs);
        let change = out_of_sight(StateChanged::new(state, trigger, reason)?, &logs);
        let change = store.end_of_start(id, change, false)?;
        store.change_state(id, change).map(drop)
    }

    /// Repeats `work` until it ends in anything but a failure of the event store.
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

    /// Also counts the leads that work, but not the [terminals](Self::busy_terminals).
    pub(crate) fn active_tasks(&self) -> u32 {
        let tasks = self.running().as_mut().map_or(0, |running| {
            while running.tasks.try_join_next().is_some() {}
            u32::try_from(running.tasks.len()).unwrap_or(u32::MAX)
        });
        tasks.saturating_add(self.0.leads.working())
    }

    /// Dropping the returned set aborts the running ones.
    pub(crate) fn close(&self) -> JoinSet<()> {
        let mut tasks = self.running().take().unwrap_or_default().tasks;
        for mut others in [self.0.leads.close(), self.0.terminals.close()] {
            if !others.is_empty() {
                tasks.spawn(async move { while others.join_next().await.is_some() {} });
            }
        }
        tasks
    }

    fn asking(&self) -> MutexGuard<'_, HashMap<ProjectName, base::Question>> {
        self.0.asking.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn updating(&self) -> MutexGuard<'_, HashMap<ProjectName, Arc<tokio::sync::Mutex<()>>>> {
        self.0
            .updating
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    fn running(&self) -> Quick<MutexGuard<'_, Option<Running>>> {
        // The set stays valid when a holder panics.
        Quick::new(
            self.0
                .running
                .lock()
                .unwrap_or_else(PoisonError::into_inner),
        )
    }
}

/// A task that waited can have started by now. One that started at once is returned as it was then,
/// because its first reason can have a warning for the person, and the next one takes its place at
/// any moment.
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
mod seen_tests;

#[cfg(test)]
mod stopped_meanwhile_tests;

#[cfg(test)]
mod stopped_on_purpose_tests;

#[cfg(test)]
mod rules;

#[cfg(test)]
mod take_in_tests;

#[cfg(test)]
mod tests;
