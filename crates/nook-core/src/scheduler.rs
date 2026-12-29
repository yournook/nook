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
mod by_hand;
mod check_again;
mod clean;
mod close;
pub(crate) mod conflicts;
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
mod lead;
mod leftovers;
mod limit_wait;
mod look_again;
mod next_start;
mod note_issue;
mod old_git;
mod passed_over;
mod plan_issues;
mod project;
mod project_history;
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
mod retry_stop;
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
mod timeline;
mod trial;
mod unclear;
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
use crate::interruption::Interruption;
use crate::lead::seat::Leads;
use crate::lock::ProjectLock;
use crate::operation::{Answer, Hooks, Message, Said};
use crate::paths::NookDir;
use crate::project::{Project, ProjectName, Registry};
use crate::recovery::record_kept_end;
use crate::retry_stop::with_daemon;
use crate::store::{EventStore, Stores};
use crate::supervisor::Supervisor;
use crate::task::{Task, TaskId, TaskState};
use crate::task_dir;
use crate::task_run::{TaskRun, with_store};
use crate::terminal::{self, Host, Terminal};
use crate::transition::Trigger;

pub(crate) use disk::{Measures, moves_worktree};
pub(crate) use follow::{INTERVAL as FOLLOW_INTERVAL, PutOffs, Questions, Unclosed};
pub use groups::ProjectsWatcher;
use pull_request::Pushing;
pub use request::{NewTask, Work};
pub(crate) use room::Held;
use room::Short;
pub use run_all::{Field, Mistake, Needed, PlannedTask, RequestedTask};
pub(crate) use update::ensure_updatable;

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
    /// The leads of the projects, which are no tasks.
    leads: Leads,
    /// Changes whenever a task has ended.
    ended: watch::Sender<()>,
    /// Changes whenever a client has changed the projects or their groups.
    projects_changed: watch::Sender<()>,
    /// The event stores, which signal every event recorded in any project.
    stores: Stores,
    /// Who reads a worktree for a person at the moment.
    looks: Mutex<by_hand::Looks>,
    /// The tasks whose gates could not start yet after a person had pushed their commits.
    push_waits: Mutex<by_hand::Waits>,
    /// When GitHub is asked for the pull requests of branches that a person has pushed.
    asked: Mutex<by_hand::Asked>,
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
    /// What keeps the rules about closed pull requests from deciding now.
    put_offs: watch::Sender<PutOffs>,
    /// The merged tasks that could not be closed.
    unclosed: watch::Sender<Unclosed>,
    /// What the worktrees took on the disk last.
    measures: watch::Sender<Measures>,
    /// Wakes the one that measures them, after Nook has changed one without a run.
    changed_by_nook: Notify,
    /// What was added up of them last, for all who want to know.
    added: disk::AllAdded,
    /// Locked while somebody looks at [what Nook keeps](Scheduler::look_at_kept) of tasks.
    kept_look: Mutex<()>,
    /// Who is to look for conflicts between tasks, and what was found.
    conflicts: conflicts::Looks,
    /// Why nobody can tell whether these projects have tasks, as the log says it, see `unclear.rs`.
    unclear: Mutex<HashMap<ProjectName, String>>,
    /// The projects whose queued tasks are still to be started.
    passed_over: passed_over::PassedOver,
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
    /// Stops the task.
    interruption: Interruption,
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
        if task.takes_slot() {
            self.took_turn(project);
        }
        let (interruption, session) = self.control(scheduler, project, &task);
        let run =
            scheduler
                .clone()
                .run(project.clone(), task, loaded.clone(), interruption, session);
        // A run that is over is kept until it is taken out.
        while self.tasks.try_join_next().is_some() {}
        self.tasks.spawn(run);
    }

    /// Makes the active `task` one that a client can reach. Returns the other side of its controls.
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
            leads: Leads::default(),
            ended: watch::Sender::new(()),
            projects_changed: watch::Sender::new(()),
            looks: Mutex::default(),
            push_waits: Mutex::default(),
            asked: Mutex::default(),
            pushed: Notify::new(),
            to_push: Notify::new(),
            to_start: Notify::new(),
            closed: Notify::new(),
            held: watch::Sender::default(),
            restart: Notify::new(),
            issues: Mutex::new(()),
            job_ends: Mutex::default(),
            questions: Mutex::default(),
            put_offs: watch::Sender::default(),
            unclosed: watch::Sender::default(),
            measures: watch::Sender::default(),
            changed_by_nook: Notify::new(),
            added: disk::AllAdded::default(),
            kept_look: Mutex::default(),
            conflicts: conflicts::Looks::default(),
            unclear: Mutex::default(),
            passed_over: passed_over::PassedOver::default(),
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
    /// By then, it is recorded where the run left the branch. So a commit that somebody makes once
    /// this has returned is not taken for one of the run.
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

    /// Like [`wait`](Self::wait), but looks at the task only each time that `news` says something.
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

    /// Waits for the first end of the task after the event `seq`. Nook can have started the task
    /// again by the time that this looks.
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

    /// What `read` finds about a task that a client waits for, once the event store works.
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
        interruption: Interruption,
        session: (Host, changes::Shared),
    ) {
        tracing::info!(project = project.as_str(), task = %task.id, "started the task");
        let git_dir = loaded.0.git_dir.clone();
        // The future of a whole run is large.
        let runs = Box::pin(self.run_to_end(&project, &task, loaded, &interruption, session));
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
        interruption: &Interruption,
        (host, changes): (Host, changes::Shared),
    ) -> Result<(), Error> {
        // Left here if the agent is never started, so that the session ends for the
        // clients only after the error is recorded.
        let mut host = Some(host);
        let session = (&mut host, &changes);
        let git_dir = config.0.git_dir.clone();
        let Err(error) = self
            .run_steps(project, task, config, interruption, session)
            .await
        else {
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
        if recorded.await? {
            return Ok(());
        }
        let cancel = interruption.requested();
        self.end_with_error((project, id), &error, failure, cancel)
            .await
    }

    /// Moves the task to Error because of `error`, unless it is not active, once it is known whether
    /// it was [stopped with the daemon](with_daemon) or `cancel` completes. The log says `failure` if
    /// that cannot be recorded, which is tried until the store works.
    async fn end_with_error(
        &self,
        (project, id): (&ProjectName, TaskId),
        error: &Error,
        failure: &str,
        cancel: impl Future<Output = ()>,
    ) -> Result<(), Error> {
        let (project, reason) = (project.clone(), describe(error));
        // Only a step that waited for the start of its project leaves this to be recorded here.
        let by_user = matches!(error, Error::Interrupted { .. });
        let ends = {
            let (project, reason) = (project.clone(), reason.clone());
            move |this: &Self| {
                let store = this.open_store(&project)?;
                let ends = this.error_of(&project, &store, id, reason.clone(), by_user)?;
                Ok((store, ends))
            }
        };
        let (mut store, ends) = self.until_store_works(id, failure, ends).await?;
        if let Some(ends) = ends {
            with_daemon::settle(&self.0.supervisor, &mut store, id, &ends, cancel).await;
        }
        self.until_store_works(id, failure, move |this| {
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
        interruption: &Interruption,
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
            interruption,
            project,
            git_dir: registered.git_dir,
            environment: { environment.with_overrides(&loaded.config.env) }
                .with_temporary(temporary),
            daemon_environment: environment,
            conflicts: &self.0.conflicts,
            questions: &self.0.questions,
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

    /// The store of `project`, which is empty and only to be read if there is no database. What can
    /// come before the first task asks [`Stores::create`].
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
        if let Some(ends) = self.error_of(project, &store, id, reason, by_user)? {
            store.change_state(id, ends)?;
        }
        Ok(())
    }

    /// The change that [`record_error`](Self::record_error) records, or `None` if the task is not
    /// active. `store` is that of the project.
    fn error_of(
        &self,
        project: &ProjectName,
        store: &EventStore,
        id: TaskId,
        reason: String,
        by_user: bool,
    ) -> Result<Option<StateChanged>, Error> {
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
            | TaskState::Merged => return Ok(None),
        };
        let logs = crate::task_log::run_dir(&self.0.nook.task_logs(project, id), runs);
        let change = StateChanged::new(state, trigger, reason)?.out_of_sight(&logs);
        store.end_of_start(id, change, false).map(Some)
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

    /// The number of tasks and trials that are running, over all projects, and of the leads that
    /// work, so of all that a stop of the daemon would interrupt.
    pub(crate) fn active_tasks(&self) -> u32 {
        let tasks = self.running().as_mut().map_or(0, |running| {
            while running.tasks.try_join_next().is_some() {}
            u32::try_from(running.tasks.len()).unwrap_or(u32::MAX)
        });
        tasks.saturating_add(self.0.leads.working())
    }

    /// Starts no task and no lead from now on and returns the running ones. Dropping the
    /// returned set aborts them. Looks for conflicts end at once, because nobody needs them now.
    pub(crate) fn close(&self) -> JoinSet<()> {
        self.0.conflicts.stop();
        let mut tasks = self.running().take().unwrap_or_default().tasks;
        let mut leads = self.0.leads.close();
        if !leads.is_empty() {
            tasks.spawn(async move { while leads.join_next().await.is_some() {} });
        }
        tasks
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
mod silent_conversation_tests;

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
