//! Starting tasks within the limit of their project.
//!
//! At most `max_parallel` tasks of a project are active, that is Preparing,
//! Running, or Verifying. The rest wait in Queued and start in the order they
//! were requested. The event store is the only record of the queue and of the
//! slots, so a restarted daemon goes on from it.
//!
//! When a task ends, the scheduler starts queued tasks until the slots are
//! full again. The limit is read from both `nook.toml` files each time, so a
//! change takes effect without a restart.
//!
//! A task that has ended can be rechecked: its checks run again in a slot, as a
//! new run of the task. A recheck never waits in Queued. Queued leads to
//! Preparing, which creates a worktree, and what was verified could change
//! while it waited.
//!
//! A task that failed or ended in an error can be retried: its agent runs again in
//! the same worktree, as a new run of the task. A retry waits in Queued like a new
//! task. Unlike a new one, it then already has a worktree and a branch.
//!
//! The user can start a conversation about a task that has stopped in any way: an
//! interactive agent runs in the same worktree, as a new run of the task. The user is
//! waiting, so it starts also if every slot is in use. The project then has more
//! active tasks than its limit, and no other task starts until there are fewer again.
//!
//! At most one exclusive check runs at a time, over the tasks of every project. The
//! others wait in the order in which they got there, see [`crate::exclusive`], and
//! their tasks keep their slots.
//!
//! A client can wait until a task has ended and can interrupt one. The state in
//! the event store decides both; the scheduler only wakes the waiting clients
//! and passes the interruption to the step that runs.
//!
//! A client can also follow the events of a project. Every event store that the
//! scheduler opens signals one channel after each commit, and a
//! [`Subscription`] reads what is new from the store when that happens. The
//! scheduler keeps nothing for it.
//!
//! A task that has passed is pushed and gets its pull request, see `push.rs`. The pull
//! requests of the tasks are followed on GitHub, see `follow.rs`, and merged or closed there
//! when the user says so, see `end.rs`.
//!
//! The event store can fail for a while, for example on a full disk. The end of
//! a task and the start of the next one are then tried again until the store
//! works, and a waiting client keeps waiting.

mod end;
mod error;
mod fix;
mod follow;
mod push;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::num::NonZeroUsize;
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

pub use error::SchedulerError;
use tokio::sync::{Notify, watch};
use tokio::task::{JoinSet, spawn_blocking};
use tokio::time::sleep;

use crate::Error;
use crate::activity::Activity;
#[cfg(doc)]
use crate::branch::BranchError;
use crate::branch::{BranchName, base_branch, ensure_at, known_names};
#[cfg(doc)]
use crate::changes::ChangesError;
use crate::changes::{self, ChangesSoFar};
#[cfg(doc)]
use crate::config::ConfigError;
use crate::config::{Config, load_project};
use crate::conversation::{self, ConversationError};
use crate::decision;
use crate::environment::Environment;
use crate::error::describe;
use crate::event::{
    IssueOpened, PullRequest, Retry, StateChanged, TaskCreated, Verdict, current_run,
};
use crate::exclusive::Line;
#[cfg(doc)]
use crate::issue::IssueError;
use crate::issue::{self, Issue, NamedIssue, OpenIssues};
use crate::limit::GateLimit;
use crate::lock::ProjectLock;
#[cfg(doc)]
use crate::note_issue::NoteIssueError;
use crate::note_issue::{self, IssueDraft};
use crate::paths::NookDir;
use crate::pattern::PathPattern;
use crate::prepared;
use crate::project::{self, ProjectError, ProjectName, Registry};
use crate::pull_request::{Plan, PullRequestError, Push, Target};
#[cfg(doc)]
use crate::recheck::RecheckError;
use crate::recheck::{self, Recheck};
#[cfg(doc)]
use crate::retry::RetryError;
use crate::retry::{self, History};
use crate::status::{self, TaskDetails, TaskReport, UnfinishedState};
use crate::store::{EventStore, StoreError};
use crate::subscription::{Subscription, SubscriptionError};
use crate::supervisor::Supervisor;
use crate::task::{Task, TaskError, TaskId, TaskState, TaskTitle};
use crate::task_git::{TaskGit, TaskGitError};
use crate::task_log::{self, TaskLogError};
use crate::task_run::{TaskRun, with_store};
use crate::terminal::{self, Attachment, Host, Terminal, TerminalError, TerminalSize};
use crate::transition::Trigger;
#[cfg(doc)]
use crate::worktree::WorktreeError;
use crate::worktree::{self, Cleaned, Dropped, has_worktree};

pub(crate) use follow::INTERVAL as FOLLOW_INTERVAL;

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
    /// The tasks that are running, or `None` once closed. Locked while a task
    /// is started, so that no task becomes active after the close.
    running: Mutex<Option<Running>>,
    /// Changes whenever a task has ended.
    ended: watch::Sender<()>,
    /// Changes after every event recorded in any project.
    recorded: watch::Sender<()>,
    /// Wakes the one that follows the pull requests after a push.
    pushed: Notify,
    /// Wakes the one that pushes the tasks: one may have passed, or a push is over.
    to_push: Notify,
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

/// What the agent of a new task is started for.
#[derive(Debug)]
pub(crate) enum Work {
    /// To do this on its own.
    Prompt(String),
    /// To talk to the user, perhaps about this first.
    Conversation(Option<String>),
}

/// What a client asks for when it creates a task.
#[derive(Debug)]
pub(crate) struct NewTask {
    /// The name of the branch to create. If it is missing, the branch is named after
    /// the issue, or after the ID of the task if there is none.
    pub(crate) branch: Option<String>,
    /// The name of a configured agent, or the first one if missing.
    pub(crate) agent: Option<String>,
    /// The files that the task is expected to change. Not judged if empty.
    pub(crate) scope: Vec<PathPattern>,
    pub(crate) work: Work,
    pub(crate) issue: Option<Issue>,
    pub(crate) title: Option<TaskTitle>,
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

/// Another run of the agent of a task that has ended.
struct Again {
    /// What starts the run, and what queues it.
    triggers: (Trigger, Trigger),
    reason: String,
    retry: Retry,
}

/// Keeps other requests from pushing a task until it is dropped.
struct Pushing<'a> {
    scheduler: &'a Scheduler,
    key: (ProjectName, TaskId),
}

impl<'a> Pushing<'a> {
    fn new(scheduler: &'a Scheduler, project: &ProjectName, id: TaskId) -> Result<Self, Error> {
        let key = (project.clone(), id);
        let mut running = scheduler.running();
        let running = running.as_mut().ok_or(Error::DaemonStopping)?;
        if !running.pushing.insert(key.clone()) {
            return Err(PullRequestError::PushInProgress { id }.into());
        }
        Ok(Self { scheduler, key })
    }
}

impl Drop for Pushing<'_> {
    fn drop(&mut self) {
        if let Some(running) = self.scheduler.running().as_mut() {
            running.pushing.remove(&self.key);
        }
        // The task may have passed again meanwhile.
        self.scheduler.0.to_push.notify_one();
    }
}

impl Running {
    /// Runs `task`, which is Preparing, Running for a conversation, or Verifying for a
    /// recheck, on `scheduler`.
    fn start(&mut self, scheduler: &Scheduler, project: &ProjectName, task: Task) {
        let (interrupt, interrupted) = watch::channel(false);
        let (host, terminal) = terminal::channel();
        let changes = changes::Shared::default();
        let controls = Controls {
            interrupt,
            terminal,
            changes: changes.clone(),
        };
        self.controls.insert((project.clone(), task.id), controls);
        let run = scheduler
            .clone()
            .run(project.clone(), task, interrupted, (host, changes));
        self.tasks.spawn(run);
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
            line: Line::default(),
            running: Mutex::new(Some(Running::default())),
            ended: watch::Sender::new(()),
            recorded: watch::Sender::new(()),
            pushed: Notify::new(),
            to_push: Notify::new(),
        }))
    }

    /// Creates a task that asks an agent of `project` to do `prompt`, and
    /// returns it without waiting for it: Preparing if a slot is free, and
    /// Queued otherwise. `branch` is the name of the branch to create and
    /// defaults to [`BranchName::for_task`]. `agent` is the name of a configured
    /// agent and defaults to the first one. `scope` are the files that the task is
    /// expected to change, and empty if that is not to be judged.
    ///
    /// # Errors
    ///
    /// Returns [`Error::DaemonStopping`] once the scheduler is closed,
    /// [`ProjectError::ProjectNotFound`] if there is no such project, and the errors
    /// of [`config::load`](crate::config::load),
    /// [`Config::agent`](crate::config::Config::agent), [`BranchName::parse`] and
    /// [`EventStore::request_task`].
    ///
    /// # Panics
    ///
    /// Panics if creating the task panics.
    pub async fn request(
        &self,
        project: ProjectName,
        branch: Option<String>,
        agent: Option<String>,
        scope: Vec<PathPattern>,
        prompt: String,
    ) -> Result<Task, Error> {
        self.request_new(
            project,
            NewTask {
                branch,
                agent,
                scope,
                work: Work::Prompt(prompt),
                issue: None,
                title: None,
            },
        )
        .await
    }

    /// Creates a task like [`Scheduler::request`], but with an agent that the user
    /// talks to on a terminal, which [`Scheduler::attach`] gives access to. The
    /// agent may start without a `prompt`.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Scheduler::request`], [`ConfigError::NoInteractiveArgs`] if
    /// the agent cannot run interactively, and [`ConfigError::PromptNotPassed`] if it
    /// would not get the `prompt`.
    ///
    /// # Panics
    ///
    /// Panics if creating the task panics.
    pub async fn request_interactive(
        &self,
        project: ProjectName,
        branch: Option<String>,
        agent: Option<String>,
        scope: Vec<PathPattern>,
        prompt: Option<String>,
    ) -> Result<Task, Error> {
        self.request_new(
            project,
            NewTask {
                branch,
                agent,
                scope,
                work: Work::Conversation(prompt),
                issue: None,
                title: None,
            },
        )
        .await
    }

    /// Creates the task `new`, as [`Scheduler::request`] and
    /// [`Scheduler::request_interactive`] do.
    pub(crate) async fn request_new(
        &self,
        project: ProjectName,
        new: NewTask,
    ) -> Result<Task, Error> {
        let this = self.clone();
        spawn_blocking(move || this.request_now(&project, new))
            .await
            .expect("creating a task does not panic")
    }

    fn request_now(&self, project: &ProjectName, new: NewTask) -> Result<Task, Error> {
        let NewTask {
            branch,
            agent,
            scope,
            work,
            issue,
            title,
        } = new;
        let (registered, loaded) = load_project(&self.0.nook, project)?;
        let limit = loaded.config.max_parallel;
        let agent = loaded.config.agent(agent.as_deref())?;
        if let Work::Conversation(prompt) = &work {
            agent.check_interactive(prompt.is_some())?;
        }
        let agent = agent.name.clone();
        let branch = branch
            .map(|name| BranchName::parse(&registered.git_dir, &name))
            .transpose()?;
        let from_issue = match &issue {
            Some(issue) if branch.is_none() => {
                let used = known_names(&registered.git_dir)?;
                Some((BranchName::for_issue(issue), used))
            }
            _ => None,
        };
        let mut store = self.open_store(project)?;
        let mut running = self.running();
        let running = running.as_mut().ok_or(Error::DaemonStopping)?;
        // The project may have been removed while the configuration was read. From
        // here on it cannot be.
        Registry::load(&self.0.nook)?.find_by_name(project)?;
        // No other task is created while `running` is locked, so none takes the name.
        let branch = match from_issue {
            Some((name, used)) => Some(self.free_name(project, &store, name, used)?),
            None => branch,
        };
        let task = store.request_task(limit, |id, trigger| {
            let branch = branch.unwrap_or_else(|| BranchName::for_task(id));
            let reason = match trigger {
                Trigger::Run => "a slot was free".to_owned(),
                _ => format!("waiting for one of {limit} slots"),
            };
            let worktree = self.0.nook.task_worktree(project, &branch);
            let created = TaskCreated::new(trigger, branch.as_str().to_owned(), worktree, reason)?
                .with_agent(agent)
                .with_scope(scope)
                .with_issue(issue)
                .with_title(title);
            Ok(match work {
                Work::Prompt(prompt) => created.with_prompt(prompt),
                Work::Conversation(Some(prompt)) => created.with_prompt(prompt).interactive(),
                Work::Conversation(None) => created.interactive(),
            })
        })?;
        Ok(self.start_requested(running, &mut store, project, limit, task))
    }

    /// `name`, with a number after it if a branch in `used`, a task of `project`, or a
    /// worktree has it.
    ///
    /// The names of closed tasks are not used again, because their branches may still
    /// be on GitHub, where a new one could not be pushed.
    fn free_name(
        &self,
        project: &ProjectName,
        store: &EventStore,
        name: BranchName,
        mut used: Vec<String>,
    ) -> Result<BranchName, Error> {
        for task in store.tasks()? {
            // The branch `fix/login` has the worktree `fix-login`.
            let directory = task.worktree.file_name();
            used.extend(directory.map(|name| name.to_string_lossy().into_owned()));
            used.push(task.branch);
        }
        Ok(name.first_free(&used, |name| {
            let worktree = self.0.nook.task_worktree(project, name);
            worktree.symlink_metadata().is_ok()
        }))
    }

    /// Starts `task`, which was just recorded, if it is Preparing. Returns the task
    /// as it is then.
    fn start_requested(
        &self,
        running: &mut Running,
        store: &mut EventStore,
        project: &ProjectName,
        limit: NonZeroUsize,
        task: Task,
    ) -> Task {
        if task.state == TaskState::Preparing {
            running.start(self, project, task.clone());
            return task;
        }
        // Usually the slots are full and there is nothing to start. There is if
        // the limit was raised or could not be read earlier, and the new task
        // may then start too.
        let current = self
            .fill(running, store, project, limit)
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
    /// Returns [`ProjectError::ProjectNotFound`] and [`TaskError::TaskNotFound`] if there
    /// is no such project or task, and [`StoreError::DatabaseTooNew`] if a newer
    /// nook has migrated the event store.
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

    /// Follows the events of `project`: the returned [`Subscription`] gives
    /// the current tasks first, or with `after` only the events recorded after
    /// the event with that sequence number, and then every later event in
    /// order, without a gap or a duplicate.
    ///
    /// # Errors
    ///
    /// Returns [`ProjectError::ProjectNotFound`] if there is no such project,
    /// [`SubscriptionError::EventNotFound`] if `after` is past the last event, which
    /// means that the client followed another event store, and the errors of
    /// reading the event store.
    ///
    /// # Panics
    ///
    /// Panics if reading the event store panics.
    pub async fn subscribe(
        &self,
        project: ProjectName,
        after: Option<u64>,
    ) -> Result<Subscription, Error> {
        Registry::load(&self.0.nook)?.find_by_name(&project)?;
        // Taken before anything is read, so that no event is missed between
        // what the subscription reads and the signal that wakes it.
        let recorded = self.0.recorded.subscribe();
        if let Some(seq) = after {
            let last = self.with_store(&project, EventStore::last_seq).await?;
            if seq > last {
                return Err(SubscriptionError::EventNotFound { seq, last }.into());
            }
        }
        Ok(Subscription::new(self.clone(), project, recorded, after))
    }

    /// Attaches a client to the terminal of the agent of an interactive task. The
    /// terminal gets the `size` of the client. Waits while the task is queued.
    ///
    /// Any number of clients can be attached. All of them see the same and can
    /// type, and the last one that gives a size decides about it.
    ///
    /// # Errors
    ///
    /// Returns [`ProjectError::ProjectNotFound`] and [`TaskError::TaskNotFound`] if there is
    /// no such project or task, [`TerminalError::NotInteractive`] if the task is not
    /// interactive, [`TerminalError::SessionEnded`] if it has ended,
    /// [`Error::DaemonStopping`] once the scheduler is closed, and the errors of
    /// reading the event store.
    ///
    /// # Panics
    ///
    /// Panics if reading the event store panics.
    pub async fn attach(
        &self,
        project: ProjectName,
        id: TaskId,
        size: TerminalSize,
    ) -> Result<Attachment, Error> {
        Registry::load(&self.0.nook)?.find_by_name(&project)?;
        // Subscribed before the state is read, so that no start is missed.
        let mut recorded = self.0.recorded.subscribe();
        loop {
            let (state, interactive) = self
                .with_store(&project, move |store| {
                    let task = store.task(id)?;
                    Ok((task.state, task.interactive))
                })
                .await?;
            if !interactive {
                return Err(TerminalError::NotInteractive { id }.into());
            }
            // A task leaves the queue while the lock is held, so one that is seen
            // as started here has its controls, or had them.
            let terminal = match self.running().as_ref() {
                Some(running) => running
                    .controls
                    .get(&(project.clone(), id))
                    .map(|controls| controls.terminal.clone()),
                None => return Err(Error::DaemonStopping),
            };
            match terminal {
                Some(terminal) => return Ok(terminal.attach(size)),
                None if state == TaskState::Queued => {}
                None => return Err(TerminalError::SessionEnded { id, state }.into()),
            }
            recorded
                .changed()
                .await
                .expect("the scheduler keeps the sender");
        }
    }

    /// Ends the session of an interactive agent that runs, and returns without waiting
    /// for that. The task goes on to Verifying, as if the agent had exited with code
    /// 0. Nothing happens if the agent exits by itself meanwhile.
    ///
    /// # Errors
    ///
    /// Returns [`ProjectError::ProjectNotFound`] and [`TaskError::TaskNotFound`] if there is
    /// no such project or task, [`TerminalError::NotInteractive`] if the task is not
    /// interactive, [`TerminalError::NoSession`] if its agent does not run,
    /// [`Error::DaemonStopping`] once the scheduler is closed, and the errors of
    /// reading the event store.
    ///
    /// # Panics
    ///
    /// Panics if reading the event store panics.
    pub async fn finish_session(&self, project: ProjectName, id: TaskId) -> Result<(), Error> {
        let this = self.clone();
        spawn_blocking(move || {
            this.in_session(&project, id, &[TaskState::Running], |controls| {
                controls.terminal.finish();
            })
        })
        .await
        .expect("finishing a session does not panic")
    }

    /// What the agent of an interactive task has changed since its session started,
    /// whether it committed it or not, with the number of the computation that found
    /// it. Left out if it is the same as at the computation `known`.
    ///
    /// However many clients ask, the worktree is looked at once in a while. The
    /// answer is also there while the gates run.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`finish_session`](Self::finish_session), and
    /// [`ChangesError::ReadChanges`] if the changes cannot be found out.
    ///
    /// # Panics
    ///
    /// Panics if an earlier computation panicked.
    pub async fn changes_so_far(
        &self,
        project: ProjectName,
        id: TaskId,
        known: Option<u64>,
    ) -> Result<(u64, Option<ChangesSoFar>), Error> {
        let this = self.clone();
        spawn_blocking(move || {
            let states = [TaskState::Running, TaskState::Verifying];
            let changes =
                this.in_session(&project, id, &states, |controls| controls.changes.clone())?;
            let mut changes = changes.lock().expect("comparing files does not panic");
            match changes.as_mut() {
                Some(changes) => changes.since(known),
                // The agent is about to start.
                None => Ok((0, None)),
            }
        })
        .await
        .expect("reading the changes does not panic")
    }

    /// Calls `with` with what reaches the interactive task `id`, which has to be in one
    /// of the `states`.
    fn in_session<T>(
        &self,
        project: &ProjectName,
        id: TaskId,
        states: &[TaskState],
        with: impl FnOnce(&Controls) -> T,
    ) -> Result<T, Error> {
        Registry::load(&self.0.nook)?.find_by_name(project)?;
        let store = self.open_store(project)?;
        let running = self.running();
        let running = running.as_ref().ok_or(Error::DaemonStopping)?;
        let task = store.task(id)?;
        if !task.interactive {
            return Err(TerminalError::NotInteractive { id }.into());
        }
        match running.controls.get(&(project.clone(), id)) {
            Some(controls) if states.contains(&task.state) => Ok(with(controls)),
            _ => Err(TerminalError::NoSession {
                id,
                state: task.state,
            }
            .into()),
        }
    }

    /// Interrupts a task and returns without waiting for its end. An active
    /// task stops what it runs and ends in Error. A queued one is cancelled,
    /// so it ends in Cleaned without having started, unless it is queued for a
    /// retry: that one has a worktree, which [`clean`](Self::clean) removes. One
    /// that has ended is left as it is.
    ///
    /// # Errors
    ///
    /// Returns [`Error::DaemonStopping`] once the scheduler is closed,
    /// [`ProjectError::ProjectNotFound`] and [`TaskError::TaskNotFound`] if there is no
    /// such project or task, [`SchedulerError::NotStoppable`] if the task is queued for a
    /// retry, and the errors of [`EventStore::change_state`].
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
        let mut store = self.open_store(&project)?;
        // Held to the end, so that a queued task does not start meanwhile.
        let running = self.running();
        let running = running.as_ref().ok_or(Error::DaemonStopping)?;
        let task = store.task(id)?;
        if let Some(controls) = running.controls.get(&(project, id)) {
            controls.interrupt.send_replace(true);
        } else if task.state == TaskState::Queued {
            if current_run(&store.events(id)?) > 1 {
                return Err(SchedulerError::NotStoppable {
                    id,
                    state: task.state,
                }
                .into());
            }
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

    /// Stops an active task: stops the process group of the step that runs,
    /// waits until the task has ended, and returns it. It is then in Error,
    /// unless it ended in another way before the step could be stopped.
    ///
    /// # Errors
    ///
    /// Returns [`SchedulerError::NotStoppable`] if the task is queued or has ended,
    /// [`Error::DaemonStopping`] once the scheduler is closed, and the errors
    /// of [`Scheduler::wait`].
    ///
    /// # Panics
    ///
    /// Panics if stopping the task panics.
    pub async fn stop(&self, project: &ProjectName, id: TaskId) -> Result<Task, Error> {
        let (this, name) = (self.clone(), project.clone());
        spawn_blocking(move || this.interrupt_active(name, id))
            .await
            .expect("stopping a task does not panic")?;
        self.wait(project, id).await
    }

    fn interrupt_active(&self, project: ProjectName, id: TaskId) -> Result<(), Error> {
        Registry::load(&self.0.nook)?.find_by_name(&project)?;
        let store = self.open_store(&project)?;
        // Held to the end, so that a queued task does not start meanwhile.
        let running = self.running();
        let running = running.as_ref().ok_or(Error::DaemonStopping)?;
        let state = store.task(id)?.state;
        match running.controls.get(&(project, id)) {
            // A task that has just ended can still have its controls.
            Some(controls) if !state.is_finished() => {
                controls.interrupt.send_replace(true);
                Ok(())
            }
            _ => Err(SchedulerError::NotStoppable { id, state }.into()),
        }
    }

    /// Cleans a task as [`worktree::clean`] does: removes the worktree of a
    /// finished one, and its branch if that is merged into the base branch of
    /// the project, and cancels a queued one. One that is queued for a retry is
    /// cancelled and loses its worktree too. No queued task of the project starts
    /// until this is over.
    ///
    /// # Errors
    ///
    /// Returns [`ProjectError::ProjectNotFound`] if there is no such project, and the
    /// errors of [`config::load`](crate::config::load) and [`worktree::clean`].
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
        let (registered, loaded) = load_project(&self.0.nook, project)?;
        let base = base_branch(&registered.git_dir, &loaded.config)?;
        let mut store = self.open_store(project)?;
        let lock = self.0.nook.project_lock(project);
        let cleaned = {
            // `running` is not locked meanwhile, because git may take long.
            let _pause = QueuePause::new(self, project);
            worktree::clean(&mut store, &lock, &registered.git_dir, id, &base)
        };
        self.after_closing(project);
        cleaned
    }

    /// Tells those who wait that a task may have ended, and starts queued tasks,
    /// because a slot may have become free during the pause.
    fn after_closing(&self, project: &ProjectName) {
        self.0.ended.send_replace(());
        if let Err(error) = self.try_start_queued_of(project) {
            tracing::error!(
                project = project.as_str(),
                error = describe(&error),
                "could not start the queued tasks of the project"
            );
        }
    }

    /// Gives up a task that is queued or has ended, with a `note` of the user on
    /// why. Its worktree is removed, and its branch and logs are kept. What is not
    /// committed in the worktree is committed to the branch first, except for
    /// ignored files. No queued task of the project starts until this is over.
    ///
    /// # Errors
    ///
    /// Returns [`Error::DaemonStopping`] once the scheduler is closed,
    /// [`ProjectError::ProjectNotFound`] and [`TaskError::TaskNotFound`] if there is no such
    /// project or task, [`WorktreeError::NotDroppable`] if the task is active or closed,
    /// [`WorktreeError::CopiesEdited`] if a file that nook copied into the worktree was
    /// edited, [`TaskGitError::WorktreeGone`] or [`TaskGitError::NotOnTaskBranch`] if the worktree
    /// is not one of the repository or is on another branch, and the errors of
    /// committing, of [`config::load`](crate::config::load), and of the event store.
    ///
    /// # Panics
    ///
    /// Panics if dropping the task panics.
    pub async fn drop_task(
        &self,
        project: ProjectName,
        id: TaskId,
        note: Option<String>,
    ) -> Result<Dropped, Error> {
        let this = self.clone();
        spawn_blocking(move || this.drop_now(&project, id, note))
            .await
            .expect("dropping a task does not panic")
    }

    fn drop_now(
        &self,
        project: &ProjectName,
        id: TaskId,
        note: Option<String>,
    ) -> Result<Dropped, Error> {
        let (registered, loaded) = load_project(&self.0.nook, project)?;
        let base = base_branch(&registered.git_dir, &loaded.config)?;
        let mut store = self.open_store(project)?;
        let place = worktree::Place {
            lock: &self.0.nook.project_lock(project),
            repo: &registered.git_dir,
            index: self.0.nook.task_index(project, id),
            loaded: &loaded,
            base: &base,
        };
        let note = note.filter(|note| !note.trim().is_empty());
        let dropped = {
            let _pause = QueuePause::new(self, project);
            if store.task(id)?.state.is_finished() {
                self.wait_until_over(project, id)?;
            }
            worktree::drop_task(&mut store, &place, id, note)
        };
        self.after_closing(project);
        dropped
    }

    /// Records the decision of a person about a task that needs review, as
    /// [`decision::decide`] does, and returns the task after it.
    ///
    /// `nook.toml` is not read, so a broken one does not stop a decision.
    ///
    /// # Errors
    ///
    /// Returns [`ProjectError::ProjectNotFound`] if there is no such project, and the
    /// errors of [`decision::decide`].
    ///
    /// # Panics
    ///
    /// Panics if deciding panics.
    pub async fn decide(
        &self,
        project: ProjectName,
        id: TaskId,
        verdict: Verdict,
    ) -> Result<Task, Error> {
        let this = self.clone();
        spawn_blocking(move || this.decide_now(&project, id, verdict))
            .await
            .expect("deciding about a task does not panic")
    }

    fn decide_now(
        &self,
        project: &ProjectName,
        id: TaskId,
        verdict: Verdict,
    ) -> Result<Task, Error> {
        let registered = Registry::load(&self.0.nook)?.find_by_name(project)?;
        let mut store = self.open_store(project)?;
        let lock = self.0.nook.project_lock(project);
        let decided = decision::decide(&mut store, &lock, &registered.git_dir, id, verdict);
        self.0.to_push.notify_one();
        decided
    }

    /// Lists the open issues of the repository on GitHub that the project pushes to.
    ///
    /// # Errors
    ///
    /// Returns [`ProjectError::ProjectNotFound`] if there is no such project,
    /// [`Error::NoRemote`], [`Error::SeveralPushUrls`], and [`Error::NotOnGitHub`] if it
    /// has no repository on GitHub, and [`Error::GitHubCliMissing`],
    /// [`Error::GitHubLoginMissing`], [`Error::NoAccessToRepository`], and
    /// [`Error::GitHub`] if GitHub cannot be asked.
    ///
    /// # Panics
    ///
    /// Panics if listing the issues panics.
    pub async fn open_issues(&self, project: ProjectName) -> Result<OpenIssues, Error> {
        let this = self.clone();
        spawn_blocking(move || {
            let registry = Registry::load(&this.0.nook)?;
            let repo = &registry.find_by_name(&project)?.git_dir;
            issue::open_issues(repo, &this.0.environment)
        })
        .await
        .expect("listing the issues does not panic")
    }

    /// Reads the issue `number` of the repository on GitHub that the project pushes to,
    /// whether it is open or closed.
    ///
    /// # Errors
    ///
    /// Returns [`IssueError::IssueNotFound`], [`IssueError::NotAnIssue`] if `number` is one of a
    /// pull request, [`IssueError::IssueMoved`], and the errors of [`Scheduler::open_issues`].
    ///
    /// # Panics
    ///
    /// Panics if reading the issue panics.
    pub async fn named_issue(
        &self,
        project: ProjectName,
        number: u64,
    ) -> Result<NamedIssue, Error> {
        let this = self.clone();
        spawn_blocking(move || {
            let registry = Registry::load(&this.0.nook)?;
            let repo = &registry.find_by_name(&project)?.git_dir;
            issue::named_issue(repo, &this.0.environment, number)
        })
        .await
        .expect("reading an issue does not panic")
    }

    /// Drafts an issue from the note of `run` of a task, or from its last note without an
    /// issue. Asks nobody and changes nothing.
    ///
    /// # Errors
    ///
    /// Returns [`ProjectError::ProjectNotFound`] and [`TaskError::TaskNotFound`] if there is no
    /// such project or task, [`NoteIssueError::NoNote`] if there is no such note,
    /// [`NoteIssueError::IssueOpenedAlready`] if it has an issue, [`Error::NoRemote`],
    /// [`Error::SeveralPushUrls`], and [`Error::NotOnGitHub`] if the project has no
    /// repository on GitHub, and the errors of the event store.
    ///
    /// # Panics
    ///
    /// Panics if drafting panics.
    pub async fn draft_issue(
        &self,
        project: ProjectName,
        id: TaskId,
        run: Option<u32>,
    ) -> Result<IssueDraft, Error> {
        let this = self.clone();
        spawn_blocking(move || {
            this.with_note(&project, id, |repo, _, details| {
                note_issue::draft(repo, details, run)
            })
        })
        .await
        .expect("drafting an issue does not panic")
    }

    /// Opens the issue that the user confirmed on GitHub, and records it with the task.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Scheduler::draft_issue`] for the run of `confirmed`,
    /// [`NoteIssueError::MissingIssueTitle`] if its title is blank,
    /// [`NoteIssueError::IssueRepositoryChanged`] if the project pushes to another repository
    /// by now, and [`NoteIssueError::IssueNotOpened`] if GitHub did not open it.
    ///
    /// # Panics
    ///
    /// Panics if opening the issue panics.
    pub async fn open_issue(
        &self,
        project: ProjectName,
        id: TaskId,
        confirmed: IssueDraft,
    ) -> Result<IssueOpened, Error> {
        let this = self.clone();
        spawn_blocking(move || {
            // Two clients that confirm at once get one issue: the second sees the first.
            let _alone = note_issue::OPENING
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            this.with_note(&project, id, |repo, store, details| {
                note_issue::open(store, repo, &this.0.environment, details, &confirmed)
            })
        })
        .await
        .expect("opening an issue does not panic")
    }

    fn with_note<T>(
        &self,
        project: &ProjectName,
        id: TaskId,
        work: impl FnOnce(&Path, &mut EventStore, &TaskDetails) -> Result<T, Error>,
    ) -> Result<T, Error> {
        let registry = Registry::load(&self.0.nook)?;
        let repo = registry.find_by_name(project)?.git_dir.clone();
        let mut store = self.open_store(project)?;
        let details = status::details(&store, &self.0.nook.task_logs(project, id), id)?;
        work(&repo, &mut store, &details)
    }

    /// Finds out what [`Scheduler::open_pull_request`] would do for a task. Asks
    /// GitHub and changes nothing.
    ///
    /// # Errors
    ///
    /// Returns [`ProjectError::ProjectNotFound`] and [`TaskError::TaskNotFound`] if there is no
    /// such project or task, the errors of
    /// [`commit_to_push`](crate::pull_request::commit_to_push),
    /// [`BranchError::BranchNotFound`] and [`BranchError::BranchMoved`] if the branch is gone or
    /// has another commit than the one that was checked, [`Error::NoRemote`],
    /// [`Error::SeveralPushUrls`], and [`Error::NotOnGitHub`] if there is no
    /// repository to push to, [`Error::GitHubCliMissing`],
    /// [`Error::GitHubLoginMissing`], [`Error::NoAccessToRepository`], and
    /// [`Error::GitHub`] if GitHub cannot be asked, and the errors of
    /// [`config::load`](crate::config::load) and of the event store.
    ///
    /// # Panics
    ///
    /// Panics if planning panics.
    pub async fn plan_pull_request(&self, project: ProjectName, id: TaskId) -> Result<Plan, Error> {
        let this = self.clone();
        spawn_blocking(move || {
            this.with_push(&project, id, |push, store, details| {
                push.plan(store, details)
            })
        })
        .await
        .expect("planning a pull request does not panic")
    }

    /// Pushes the commit of a Passed task that the gates ran on, and opens a pull
    /// request with `title` unless the branch has an open one. Returns the task and
    /// the pull request, which is recorded. The user has confirmed `target`.
    ///
    /// After an error it can be asked for again: nothing is pushed or opened twice.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Scheduler::plan_pull_request`],
    /// [`PullRequestError::PushInProgress`] if the task is being pushed,
    /// [`PullRequestError::PushTargetChanged`] if the push would not go to `target`,
    /// [`PullRequestError::MissingTitle`] if the title is blank, [`PullRequestError::PushFailed`], and
    /// [`PullRequestError::PullRequestNotOpened`] if only the push was done.
    ///
    /// # Panics
    ///
    /// Panics if pushing panics.
    pub async fn open_pull_request(
        &self,
        project: ProjectName,
        id: TaskId,
        target: Target,
        title: String,
        draft: bool,
    ) -> Result<(Task, PullRequest), Error> {
        let this = self.clone();
        spawn_blocking(move || {
            let opened = {
                let _pushing = Pushing::new(&this, &project, id)?;
                this.with_push(&project, id, |push, store, details| {
                    push.open(store, details, &target, &title, draft)
                })?
            };
            this.0.pushed.notify_one();
            Ok(opened)
        })
        .await
        .expect("opening a pull request does not panic")
    }

    fn with_push<T>(
        &self,
        project: &ProjectName,
        id: TaskId,
        work: impl FnOnce(&Push<'_>, &mut EventStore, &TaskDetails) -> Result<T, Error>,
    ) -> Result<T, Error> {
        let (registered, loaded) = load_project(&self.0.nook, project)?;
        let repo = &registered.git_dir;
        let push = Push {
            id,
            repo,
            lock: &self.0.nook.project_lock(project),
            base: &base_branch(repo, &loaded.config)?,
            environment: &self.0.environment,
        };
        let mut store = self.open_store(project)?;
        let details = status::details(&store, &self.0.nook.task_logs(project, id), id)?;
        work(&push, &mut store, &details)
    }

    /// Runs the checks of a task that has ended again, on the commit that was
    /// checked and without the agent, as a new run of the task, and returns the
    /// task, which is then Verifying, without waiting for the checks.
    ///
    /// Both `nook.toml` files are read again, except for the settings that the
    /// worktree was prepared with. A check whose result differs from an earlier
    /// run on the same commit, with the same command and environment, makes the
    /// task Needs review when it ends.
    ///
    /// If `more_time` is not empty, the gates that it names, which did not finish in
    /// the last run, get the new limits, for this task only. Only the checks without a
    /// result in the last run run again then, and the others keep theirs.
    ///
    /// A refusal changes nothing, and the checks are, in this order: the task
    /// is not Needs review, Failed, or Error; a person rejected it; `more_time` names a
    /// gate that finished, or gives a limit that a `nook.toml` cannot have; it has no
    /// recorded commit; its branch is gone or points elsewhere; its worktree is
    /// gone or not one of the repository; its worktree differs from the
    /// commit; and no slot is free. A queued task would take a slot first.
    ///
    /// # Errors
    ///
    /// Returns [`Error::DaemonStopping`] once the scheduler is closed,
    /// [`ProjectError::ProjectNotFound`] and [`TaskError::TaskNotFound`] if there is no
    /// such project or task, [`RecheckError::NotRecheckable`], [`RecheckError::RejectedTask`],
    /// [`RecheckError::NoMoreTime`], [`TaskError::CommitMissing`], [`BranchError::BranchNotFound`],
    /// [`BranchError::BranchMoved`], [`TaskGitError::WorktreeGone`],
    /// [`TaskGitError::WorktreeChanged`], [`RecheckError::NoFreeSlot`], the errors of
    /// [`config::load`](crate::config::load) and of the event store.
    ///
    /// # Panics
    ///
    /// Panics if rechecking the task panics.
    pub async fn recheck(
        &self,
        project: ProjectName,
        id: TaskId,
        more_time: Vec<GateLimit>,
    ) -> Result<Task, Error> {
        let this = self.clone();
        spawn_blocking(move || this.recheck_now(&project, id, more_time))
            .await
            .expect("rechecking a task does not panic")
    }

    fn recheck_now(
        &self,
        project: &ProjectName,
        id: TaskId,
        more_time: Vec<GateLimit>,
    ) -> Result<Task, Error> {
        let (registered, loaded) = load_project(&self.0.nook, project)?;
        let limit = loaded.config.max_parallel;
        let mut store = self.open_store(project)?;
        // The lock is held to the end. It is taken before `running`, and never the
        // other way round.
        let (_lock, (task, recheck)) = self.lock_when_over(project, id, || {
            let task = store.task(id)?;
            let events = store.events(id)?;
            recheck::ensure_recheckable(&task, &events)?;
            recheck::ensure_more_time_fits(&task, &events, &more_time)?;
            let recheck = Recheck::read(&task, &events)?;
            Ok((task, recheck))
        })?;

        let repo = &registered.git_dir;
        ensure_at(repo, id, &task.branch, &recheck.commit, "rechecked")?;
        if !has_worktree(repo, &task)? || !task.worktree.exists() {
            return Err(TaskGitError::WorktreeGone {
                id,
                path: task.worktree,
            }
            .into());
        }
        // What the agent may have changed in the worktree is compared here, and
        // again when the run starts.
        let worktree = recheck
            .worktree
            .unwrap_or_else(|| loaded.config.worktree.clone());
        let prepared: Vec<_> = prepared::paths(&worktree).collect();
        let index = self.0.nook.task_index(project, id);
        TaskGit::reopen(id, repo, &task.worktree, index)?
            .ensure_matches(&recheck.commit, &prepared)?;

        let mut running = self.running();
        let running = running.as_mut().ok_or(Error::DaemonStopping)?;
        // The project may have been removed while the configuration was read.
        Registry::load(&self.0.nook)?.find_by_name(project)?;
        // Queued tasks have waited longer, so they take free slots first.
        self.fill(running, &mut store, project, limit)?;
        let reason = if more_time.is_empty() {
            "the user asked for a recheck".to_owned()
        } else {
            let gates = more_time.iter().map(|gate| {
                let limit = crate::limit::show(gate.timeout);
                format!("{:?} {limit}", gate.name)
            });
            let gates: Vec<String> = gates.collect();
            format!("the user gave more time: {}", gates.join(", "))
        };
        let change =
            StateChanged::new(task.state, Trigger::Recheck, reason)?.with_more_time(more_time);
        let task = store.change_state_in_slot(id, change, limit)?;
        running.start(self, project, task.clone());
        Ok(task)
    }

    /// Runs the agent of a task that has ended again, in the worktree of the task and
    /// on top of what is there, as a new run of the task. Returns the task without
    /// waiting for the agent: Preparing if a slot is free, and Queued otherwise.
    ///
    /// The agent gets `prompt` after everything that the user asked for before
    /// ([`crate::requests`]), and without it only what they wrote when they created the
    /// task. `agent` defaults to the agent of the last run. Both `nook.toml` files are
    /// read again when the run starts. The worktree is not prepared again, and keeps the
    /// settings that it was prepared with, unless no run has finished preparing it.
    /// A dropped task gets a new worktree from its branch.
    /// If the task was created interactive, the user talks to the agent again, and
    /// there may be no prompt. Otherwise the agent works alone, also after a
    /// conversation.
    ///
    /// A refusal changes nothing.
    ///
    /// # Errors
    ///
    /// Returns [`Error::DaemonStopping`] once the scheduler is closed,
    /// [`ProjectError::ProjectNotFound`] and [`TaskError::TaskNotFound`] if there is no such
    /// project or task, [`RetryError::NotRetryable`] if the task is not Failed, Error,
    /// or Dropped, [`TaskError::PromptMissing`] if there is no prompt to use,
    /// [`ConfigError::NoInteractiveArgs`] or [`ConfigError::PromptNotPassed`] if the task is
    /// interactive and the agent cannot run so, [`TaskGitError::WorktreeGone`]
    /// if its worktree was removed or is not one of the repository,
    /// [`TaskGitError::NotOnTaskBranch`] if the worktree is on another branch,
    /// [`BranchError::BranchNotFound`] or [`RetryError::DroppedBranchGone`] if the branch is
    /// gone, and the errors of [`config::load`](crate::config::load),
    /// [`Config::agent`](crate::config::Config::agent) and of the event store.
    ///
    /// # Panics
    ///
    /// Panics if retrying the task panics.
    pub async fn retry(
        &self,
        project: ProjectName,
        id: TaskId,
        prompt: Option<String>,
        agent: Option<String>,
    ) -> Result<Task, Error> {
        let this = self.clone();
        spawn_blocking(move || this.retry_now(&project, id, prompt.as_deref(), agent.as_deref()))
            .await
            .expect("retrying a task does not panic")
    }

    fn retry_now(
        &self,
        project: &ProjectName,
        id: TaskId,
        prompt: Option<&str>,
        agent: Option<&str>,
    ) -> Result<Task, Error> {
        self.run_again(project, id, |store, history, config| {
            retry::ensure_retryable(&store.task(id)?)?;
            let prompt = prompt.or(history.requests.first()).map(str::to_owned);
            let agent = config.agent(agent.or(history.agent.as_deref()))?;
            if history.created_interactive {
                agent.check_interactive(prompt.is_some())?;
            } else if prompt.is_none() {
                return Err(TaskError::PromptMissing { id }.into());
            }
            Ok(Again {
                triggers: (Trigger::Retry, Trigger::RetryAtLimit),
                reason: "the user asked for a retry".to_owned(),
                retry: Retry {
                    prompt,
                    agent: agent.name.clone(),
                    interactive: Some(history.created_interactive),
                    fix: Vec::new(),
                },
            })
        })
    }

    /// Starts or queues another run of the agent of a task that has ended, as `ask` says,
    /// unless it refuses. `ask` is called again if it had to wait for the earlier run.
    fn run_again(
        &self,
        project: &ProjectName,
        id: TaskId,
        ask: impl Fn(&EventStore, &History, &Config) -> Result<Again, Error>,
    ) -> Result<Task, Error> {
        let (registered, loaded) = load_project(&self.0.nook, project)?;
        let limit = loaded.config.max_parallel;
        let mut store = self.open_store(project)?;
        // The lock is held to the end. It is taken before `running`, and never the
        // other way round.
        let (_lock, (task, history, again)) = self.lock_when_over(project, id, || {
            let task = store.task(id)?;
            let history = History::read(&store.events(id)?);
            let again = ask(&store, &history, &loaded.config)?;
            Ok((task, history, again))
        })?;
        // Found again when the run starts.
        let repo = &registered.git_dir;
        let index = self.0.nook.task_index(project, id);
        let base = base_branch(repo, &loaded.config)?;
        history.find_worktree(repo, &task, index, &base)?;

        let mut running = self.running();
        let running = running.as_mut().ok_or(Error::DaemonStopping)?;
        // The project may have been removed while the configuration was read.
        Registry::load(&self.0.nook)?.find_by_name(project)?;
        let task = store.request_retry(id, limit, |may_start| {
            let (trigger, reason) = if may_start {
                (again.triggers.0, again.reason)
            } else {
                let reason = format!("{}, which waits for one of {limit} slots", again.reason);
                (again.triggers.1, reason)
            };
            let change = StateChanged::new(task.state, trigger, reason)?;
            Ok(change.with_retry(again.retry))
        })?;
        Ok(self.start_requested(running, &mut store, project, limit, task))
    }

    /// Starts a conversation about a task that has stopped: its agent runs
    /// interactively in the worktree of the task, as a new run of it, and is first told
    /// why the task stopped. Returns the task, which is then Running, without waiting
    /// for the agent.
    ///
    /// It starts also if every slot is in use. When it ends, the changes are committed
    /// and checked as after every agent. A task that was Passed is Passed again at
    /// once, with the decision it had, if nothing changed.
    ///
    /// The agent is that of the last run, in a new session of its own. Both `nook.toml`
    /// files are read again when the run starts, except for the settings that the
    /// worktree was prepared with.
    ///
    /// A refusal changes nothing.
    ///
    /// # Errors
    ///
    /// Returns [`Error::DaemonStopping`] once the scheduler is closed,
    /// [`ProjectError::ProjectNotFound`] and [`TaskError::TaskNotFound`] if there is no such
    /// project or task, [`ConversationError::NoConversation`] if the task has not stopped or is
    /// closed, [`ConversationError::NeverPrepared`] if its worktree was never ready,
    /// [`ConfigError::NoInteractiveArgs`] or [`ConfigError::PromptNotPassed`] if the agent cannot
    /// run interactively or would not get the reasons, [`TaskGitError::WorktreeGone`],
    /// [`TaskGitError::NotOnTaskBranch`], and [`BranchError::BranchNotFound`] as for
    /// [`retry`](Self::retry), and the errors of
    /// [`config::load`](crate::config::load),
    /// [`Config::agent`](crate::config::Config::agent) and of the event store.
    ///
    /// # Panics
    ///
    /// Panics if starting the conversation panics.
    pub async fn start_conversation(
        &self,
        project: ProjectName,
        id: TaskId,
    ) -> Result<Task, Error> {
        let this = self.clone();
        spawn_blocking(move || this.start_conversation_now(&project, id))
            .await
            .expect("starting a conversation does not panic")
    }

    fn start_conversation_now(&self, project: &ProjectName, id: TaskId) -> Result<Task, Error> {
        let (registered, loaded) = load_project(&self.0.nook, project)?;
        let mut store = self.open_store(project)?;
        // The lock is held to the end. It is taken before `running`, and never the
        // other way round.
        let (_lock, (task, history, agent)) = self.lock_when_over(project, id, || {
            let task = store.task(id)?;
            conversation::ensure_stopped(&task)?;
            let history = History::read(&store.events(id)?);
            if !history.is_ready() {
                return Err(ConversationError::NeverPrepared { id }.into());
            }
            let agent = loaded.config.agent(history.agent.as_deref())?;
            agent.check_interactive(true)?;
            Ok((task, history, agent))
        })?;
        // Found again when the run starts.
        let repo = &registered.git_dir;
        let index = self.0.nook.task_index(project, id);
        let base = base_branch(repo, &loaded.config)?;
        history.find_worktree(repo, &task, index, &base)?;

        let mut running = self.running();
        let running = running.as_mut().ok_or(Error::DaemonStopping)?;
        // The project may have been removed while the configuration was read.
        Registry::load(&self.0.nook)?.find_by_name(project)?;
        let change = StateChanged::new(
            task.state,
            Trigger::Talk,
            "the user started a conversation".to_owned(),
        )?
        .with_retry(Retry {
            prompt: history.asked,
            agent: agent.name.clone(),
            interactive: Some(true),
            fix: Vec::new(),
        });
        let task = store.change_state(id, change)?;
        running.start(self, project, task.clone());
        Ok(task)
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
        let running = running.as_ref().ok_or(Error::DaemonStopping)?;
        Ok(!running.controls.contains_key(&(project.clone(), id)))
    }

    /// Deletes the logs of task `id`, or of every closed task of `project` if
    /// `id` is `None`. Returns the tasks that had logs, ordered by ID. The
    /// recorded events are kept.
    ///
    /// # Errors
    ///
    /// Returns [`ProjectError::ProjectNotFound`] and [`TaskError::TaskNotFound`] if there
    /// is no such project or task, [`TaskLogError::NotClosed`] if the task `id` is not
    /// Cleaned or Dropped, [`TaskLogError::DeleteTaskLogs`] if a directory cannot be
    /// deleted, and the errors of reading the event store.
    ///
    /// # Panics
    ///
    /// Panics if deleting the logs panics.
    pub async fn delete_logs(
        &self,
        project: ProjectName,
        id: Option<TaskId>,
    ) -> Result<Vec<TaskId>, Error> {
        Registry::load(&self.0.nook)?.find_by_name(&project)?;
        let nook = self.0.nook.clone();
        let name = project.clone();
        with_store(&self.0.nook, &project, move |store| {
            // A retry of a dropped task takes the lock too, so no process writes to
            // the logs of a task that is closed here.
            let _lock = ProjectLock::acquire(&nook.project_lock(&name))?;
            let closed = if let Some(id) = id {
                let state = store.task(id)?.state;
                if !state.is_closed() {
                    return Err(TaskLogError::NotClosed { id, state }.into());
                }
                vec![id]
            } else {
                let mut tasks = store.tasks()?;
                tasks.retain(|task| task.state.is_closed());
                tasks.into_iter().map(|task| task.id).collect()
            };
            let mut deleted = Vec::new();
            for id in closed {
                if task_log::delete(&nook.task_logs(&name, id))? {
                    deleted.push(id);
                }
            }
            Ok(deleted)
        })
        .await
    }

    /// Removes `project` from nook, as [`project::unregister`] does, unless one
    /// of its tasks is queued or active, or is being pushed.
    ///
    /// # Errors
    ///
    /// Returns [`Error::DaemonStopping`] once the scheduler is closed,
    /// [`ProjectError::ProjectNotFound`] if there is no such project,
    /// [`ProjectError::ProjectBusy`] if a task has not ended or is being pushed, and the
    /// errors of reading the event store and of writing the registry.
    ///
    /// # Panics
    ///
    /// Panics if removing the project panics.
    pub async fn remove_project(&self, project: ProjectName) -> Result<(), Error> {
        let this = self.clone();
        spawn_blocking(move || this.remove_project_now(&project))
            .await
            .expect("removing a project does not panic")
    }

    fn remove_project_now(&self, project: &ProjectName) -> Result<(), Error> {
        Registry::load(&self.0.nook)?.find_by_name(project)?;
        // Held to the end, so that no task is created meanwhile.
        let running = self.running();
        running.as_ref().ok_or(Error::DaemonStopping)?;
        let tasks: Vec<_> = if self.0.nook.database(project).exists() {
            self.open_store(project)?
                .tasks()?
                .into_iter()
                .filter(|task| !task.state.is_finished())
                .map(|task| (task.id, task.state))
                .collect()
        } else {
            Vec::new()
        };
        // A push goes on in a task that has ended, and after the project is gone
        // it would have nothing to record its pull request in.
        let mut pushing: Vec<_> = running
            .iter()
            .flat_map(|running| &running.pushing)
            .filter(|(name, _)| name == project)
            .map(|(_, id)| *id)
            .collect();
        pushing.sort_unstable();
        if !tasks.is_empty() || !pushing.is_empty() {
            return Err(ProjectError::ProjectBusy { tasks, pushing }.into());
        }
        project::unregister(&self.0.nook, project)?;
        Ok(())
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
        // Checked first, so that a broken store does not delay the shutdown.
        if self.running().is_none() {
            return Ok(());
        }
        let mut store = self.open_store(project)?;
        if !store.has_queued()? {
            return Ok(());
        }
        let limit = load_project(&self.0.nook, project)?.1.config.max_parallel;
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
        if running.closing.contains(project) {
            return Ok(());
        }
        while let Some(task) = store.start_next(limit)? {
            running.start(self, project, task);
        }
        Ok(())
    }

    /// Runs an active task to its end, then gives its slot to the next.
    async fn run(
        self,
        project: ProjectName,
        task: Task,
        interrupted: watch::Receiver<bool>,
        session: (Host, changes::Shared),
    ) {
        tracing::info!(project = project.as_str(), task = %task.id, "started the task");
        if let Err(error) = self
            .run_to_end(&project, &task, &interrupted, session)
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
            running.controls.remove(&(project.clone(), task.id));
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
                supervisor,
                environment,
                line,
                ..
            } = &*self.0;
            TaskRun::load(nook, supervisor, line, environment, interrupted, project)
                .await?
                .run(&mut store, task, &mut host, &changes)
                .await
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

    /// The limit of active tasks of `project`, as configured now, or `None` if it cannot be read.
    pub(crate) async fn max_parallel(&self, project: &ProjectName) -> Option<NonZeroUsize> {
        let (nook, name) = (self.0.nook.clone(), project.clone());
        let loaded = spawn_blocking(move || load_project(&nook, &name))
            .await
            .expect("loading the configuration does not panic");
        match loaded {
            Ok((_, loaded)) => Some(loaded.config.max_parallel),
            Err(error) => {
                tracing::debug!(
                    project = project.as_str(),
                    error = describe(&error),
                    "could not read max_parallel"
                );
                None
            }
        }
    }

    /// Reads the store of `project` where it may block.
    pub(crate) async fn with_store<T: Send + 'static>(
        &self,
        project: &ProjectName,
        work: impl FnOnce(&EventStore) -> Result<T, Error> + Send + 'static,
    ) -> Result<T, Error> {
        with_store(&self.0.nook, project, work).await
    }

    /// Opens the event store of `project` so that it signals every event it
    /// records to the subscriptions.
    fn open_store(&self, project: &ProjectName) -> Result<EventStore, Error> {
        EventStore::open_signaling(&self.0.nook, project, self.0.recorded.clone())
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
            TaskState::Queued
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
            let (this, work) = (self.clone(), work.clone());
            let result = spawn_blocking(move || work(&this))
                .await
                .expect("using the event store does not panic");
            let error = match result {
                Err(
                    error @ Error::Store(
                        StoreError::CreateDatabase { .. } | StoreError::Database { .. },
                    ),
                ) => error,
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

#[cfg(test)]
mod exclusive_tests;

#[cfg(test)]
mod tests {
    use std::fs;
    use std::num::NonZeroUsize;
    use std::sync::Arc;
    use std::thread;
    use std::time::{Duration, Instant};

    use nook_test_support::{FakeAgent, Step, TempHome, TestRepo, run_until_stopped};
    use tokio::sync::oneshot;
    use tokio::task::spawn_blocking;
    use tokio::time::{resume, timeout};

    use super::{NewTask, STORE_RETRY, Scheduler, SchedulerError, Work};
    use crate::Error;
    use crate::branch::{BranchError, BranchName};
    use crate::event::{Event, TaskCreated};
    use crate::issue::Issue;
    use crate::lock::ProjectLock;
    use crate::paths::NookDir;
    use crate::project::ProjectName;
    use crate::store::EventStore;
    use crate::supervisor::Supervisor;
    use crate::task::{Task, TaskId, TaskState};
    use crate::worktree::WorktreeError;

    /// The project `app`, whose agent and gate do nothing.
    struct Fixture {
        repo: TestRepo,
        project: ProjectName,
        nook: NookDir,
        scheduler: Scheduler,
        _home: TempHome,
    }

    impl Fixture {
        fn new() -> Self {
            let home = TempHome::new();
            let repo = TestRepo::init(home.path().join("repo"));
            repo.write_nook_toml(
                "[[agent]]\nname = \"fake\"\ncommand = \"true\"\nargs = [\"{prompt}\"]\n\
                 [[gate]]\nname = \"test\"\ncommand = \"true\"\n",
            );
            repo.commit("initial commit");
            home.register_project("app", repo.path());
            let nook = NookDir::new(home.nook_dir());
            let environment = [("PATH", "/usr/bin:/bin")].into_iter().collect();
            Self {
                repo,
                project: "app".parse().unwrap(),
                scheduler: Scheduler::new(nook.clone(), Arc::new(Supervisor::new()), environment),
                nook,
                _home: home,
            }
        }

        /// Starts a task from an issue with `title`, and waits for its end.
        async fn start(&self, branch: Option<&str>, title: &str) -> Result<Task, Error> {
            let new = NewTask {
                branch: branch.map(str::to_owned),
                agent: None,
                scope: Vec::new(),
                work: Work::Prompt(title.to_owned()),
                issue: Some(Issue {
                    number: 52,
                    url: "https://github.com/yournook/app/issues/52".to_owned(),
                    title: title.to_owned(),
                    body: String::new(),
                }),
                title: None,
            };
            let project = self.project.clone();
            let task = self.scheduler.request_new(project, new).await?;
            self.scheduler.wait(&self.project, task.id).await
        }

        /// The branch of a task whose name the user did not touch. It has started.
        #[track_caller]
        fn branch_of(&self, task: Result<Task, Error>) -> String {
            let task = task.unwrap();
            assert_eq!(task.state, TaskState::NeedsReview, "{task:?}");
            let worktrees = self.nook.worktrees(&self.project);
            assert_eq!(task.worktree, worktrees.join(&task.branch));
            assert!(task.worktree.join("nook.toml").exists(), "{task:?}");
            self.repo.git(&[
                "rev-parse",
                "--verify",
                &format!("refs/heads/{}", task.branch),
            ]);
            task.branch
        }
    }

    #[tokio::test]
    async fn a_task_from_an_issue_gets_a_free_name_whatever_has_the_one_from_the_title() {
        let fixture = Fixture::new();
        fixture.repo.git(&["branch", "Fix-Local"]);
        fixture.repo.git(&["branch", "fix/login"]);
        let on_origin = "refs/remotes/origin/fix-remote";
        fixture.repo.git(&["update-ref", on_origin, "HEAD"]);
        let left_over = fixture
            .nook
            .worktrees(&fixture.project)
            .join("fix-left-over");
        fs::create_dir_all(left_over).unwrap();
        for (title, branch) in [
            ("Fix the crash", "fix-the-crash"),
            ("Fix the crash!", "fix-the-crash-2"),
            ("Fix the crash?", "fix-the-crash-3"),
            ("Fix local", "fix-local-2"),
            ("Fix", "fix-2"),
            ("Fix remote", "fix-remote-2"),
            ("Fix left over", "fix-left-over-2"),
            ("直す", "issue-52"),
            ("直して", "issue-52-2"),
        ] {
            let task = fixture.start(None, title).await;
            assert_eq!(fixture.branch_of(task), branch, "{title:?}");
        }

        // The worktree of this one is `a-b`.
        fixture.start(Some("a/b"), "Other").await.unwrap();
        let task = fixture.start(None, "A b").await;
        assert_eq!(fixture.branch_of(task), "a-b-2");

        // Only the record of this one is left, but its branch may be on GitHub.
        let task = fixture.start(None, "Fix it").await.unwrap();
        let worktree = task.worktree.to_str().unwrap();
        fixture
            .repo
            .git(&["worktree", "remove", "--force", worktree]);
        fixture.repo.git(&["branch", "-D", "fix-it"]);
        let task = fixture.start(None, "Fix it").await;
        assert_eq!(fixture.branch_of(task), "fix-it-2");
    }

    #[tokio::test]
    async fn a_name_that_the_user_typed_is_taken_as_it_is_or_refused() {
        let fixture = Fixture::new();
        let task = fixture.start(Some("mine"), "Fix the crash").await.unwrap();
        assert_eq!(task.branch, "mine");
        let again = fixture.start(Some("mine"), "Fix the crash").await;
        assert!(
            matches!(
                again,
                Err(Error::Worktree(WorktreeError::BranchInUse { .. }))
            ),
            "{again:?}"
        );
        let wrong = fixture.start(Some("a..b"), "Fix the crash").await;
        assert!(
            matches!(
                wrong,
                Err(Error::Branch(BranchError::InvalidBranchName { .. }))
            ),
            "{wrong:?}"
        );
    }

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
            let created = store.request_task(NonZeroUsize::MIN, |id, trigger| {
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

        // A file where the directory of the database should be.
        let dir = nook.project_dir(&project);
        let aside = home.path().join("aside");
        fs::rename(&dir, &aside).unwrap();
        fs::write(&dir, "").unwrap();
        let id = first.id;
        let running = scheduler.running().as_mut().map(|running| {
            running.start(&scheduler, &project, first);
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

    /// A run records the Error of its agent before it compares the refs, which needs the
    /// lock of the project. So the lock holds the run where the task has ended and its
    /// controls are still there.
    #[tokio::test]
    async fn a_task_that_has_just_ended_is_not_stopped_while_its_controls_are_there() {
        let home = TempHome::new();
        let gate = home.path().join("gate");
        let agent = FakeAgent::new()
            .step(Step::WaitForFile(gate.clone()))
            .exit(1)
            .write_to(home.path());
        let repo = TestRepo::init(home.path().join("repo"));
        repo.write_nook_toml(&format!(
            "[[agent]]\nname = \"fake\"\ncommand = \"{}\"\nargs = [\"{{prompt}}\"]\n\
             [[gate]]\nname = \"test\"\ncommand = \"true\"\n",
            agent.path().display()
        ));
        repo.commit("initial commit");
        let nook = NookDir::new(home.nook_dir());
        let project: ProjectName = "app".parse().unwrap();
        home.register_project("app", repo.path());
        let store = EventStore::open(&nook, &project).unwrap();
        let environment = [("PATH", "/usr/bin:/bin")].into_iter().collect();
        let scheduler = Scheduler::new(nook.clone(), Arc::new(Supervisor::new()), environment);
        let mut recorded = scheduler.0.recorded.subscribe();
        let mut reach = async |id, state| {
            let reached = async {
                while store.task(id).unwrap().state != state {
                    recorded.changed().await.unwrap();
                }
            };
            let in_time = timeout(Duration::from_secs(60), reached).await.is_ok();
            assert!(in_time, "not {state}: {:?}", store.task(id).unwrap());
        };
        let prompt = "a prompt".to_owned();
        let request = scheduler.request(project.clone(), None, None, Vec::new(), prompt);
        let id = request.await.unwrap().id;
        // The refs to compare with are read by then, so the lock is free.
        reach(id, TaskState::Running).await;
        let lock = ProjectLock::acquire(&nook.project_lock(&project)).unwrap();
        fs::write(gate, "").unwrap();
        reach(id, TaskState::Error).await;
        let events = store.events(id).unwrap();

        let stopped = scheduler.stop(&project, id).await;

        let is_refused = matches!(
            &stopped,
            Err(Error::Scheduler(SchedulerError::NotStoppable { id: refused, state: TaskState::Error })) if *refused == id
        );
        assert!(is_refused, "{stopped:?}");
        let key = (project.clone(), id);
        let interrupted = scheduler.running().as_ref().and_then(|running| {
            let controls = running.controls.get(&key)?;
            Some(*controls.interrupt.borrow())
        });
        assert_eq!(interrupted, Some(false), "None if the controls are gone");

        let mut ended = scheduler.0.ended.subscribe();
        drop(lock);
        ended.changed().await.unwrap();
        assert_eq!(store.events(id).unwrap(), events);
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
    async fn run_again_while_the_earlier_run_ends(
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
        let mut recorded = scheduler.0.recorded.subscribe();
        let prompt = "a prompt".to_owned();
        let request = scheduler.request(project.clone(), None, None, Vec::new(), prompt);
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
                let recorded = scheduler.0.recorded.subscribe();
                let signal = recorded.borrow();
                holds.send(()).unwrap();
                block_until("the task is in Error", || {
                    store.task(id).unwrap().state == TaskState::Error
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

    #[tokio::test]
    async fn a_retry_waits_for_a_run_that_has_yet_to_compare_the_refs() {
        let ask = |scheduler: &Scheduler, project: &ProjectName, id| {
            scheduler.retry_now(project, id, None, None)
        };
        run_again_while_the_earlier_run_ends(TaskState::Running, TaskState::Preparing, ask).await;
    }

    #[tokio::test]
    async fn a_recheck_waits_for_a_run_that_has_yet_to_compare_the_refs() {
        let ask = |scheduler: &Scheduler, project: &ProjectName, id| {
            scheduler.recheck_now(project, id, Vec::new())
        };
        run_again_while_the_earlier_run_ends(TaskState::Verifying, TaskState::Verifying, ask).await;
    }

    #[tokio::test]
    async fn a_conversation_waits_for_a_run_that_has_yet_to_compare_the_refs() {
        let ask = Scheduler::start_conversation_now;
        run_again_while_the_earlier_run_ends(TaskState::Running, TaskState::Running, ask).await;
    }
}
