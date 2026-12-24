//! The event store of a project, `~/.nook/projects/<project>/nook.db`.
//!
//! Everything that happens to a task is appended to the `events` table, which is never
//! updated or deleted from; triggers reject both. What the tasks are now comes out when the
//! events are taken in one after the other, which [`crate::task::fold`] does. The stores
//! that are opened from the same [`Stores`] keep the result together, so that each event is
//! read once. The database holds nothing else but a copy of [the issues](issues) on GitHub,
//! whether the project is [stopped](stop), and [the refs](refs_read) that each run that is still
//! on read before it.
//!
//! The version of the schema and of what the events mean is in `PRAGMA user_version`. A
//! store refuses a database with another one.
//!
//! What a feature records is next to the data of its events, in the `event.rs` of the
//! feature.

mod create_all;
#[cfg(test)]
pub(crate) mod fixture;
mod issues;
mod readable;
mod refs_read;
mod stop;

use std::collections::{BTreeMap, HashMap};
use std::fs::{DirBuilder, OpenOptions};
use std::io;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use rusqlite::{Connection, ErrorCode, Params, Transaction, TransactionBehavior, params};
use serde_json::Value;
use tokio::sync::watch;

pub use self::readable::ensure_readable;
use crate::Error;
use crate::dependency::{self, Blocker};
use crate::error::describe;
use crate::event::{
    BlockersChanged, Event, RecordedEvent, StateChanged, TaskCreated, from_millis, to_millis,
};
use crate::hold::{self, Hold, Limits};
use crate::paths::NookDir;
use crate::pattern::PathPattern;
use crate::project::ProjectName;
use crate::protocol::Snapshot;
use crate::queue::{self, PrioritySource, Reschedule};
use crate::stop::{Stop, lets_start};
use crate::task::fold::{fold, fold_unarranged};
use crate::task::{Task, TaskId, TaskState};
use crate::transition::Trigger;

/// How long to wait for another connection to release the database.
const BUSY_TIMEOUT: Duration = Duration::from_secs(5);

/// How long to wait before the switch to WAL mode is tried again after another
/// connection held it up.
const WAL_RETRY: Duration = Duration::from_millis(5);

const SCHEMA: &str = include_str!("store/schema.sql");

/// The tables of the issues. A database from before version 34 has none of them, and one
/// from before 58 may lack `agreed_issues`.
const ISSUES: &str = include_str!("store/issues.sql");

/// The tables of the stop and of the refs that runs read. A database of [`VERSION`] can lack
/// them, because that was not raised for them.
const LATER: &str = concat!(
    include_str!("store/stop.sql"),
    include_str!("store/refs_read.sql")
);

/// The version of [`SCHEMA`] and [`ISSUES`], and of the events. 33 added
/// [`Event::RefsRead`], 34 added [`ISSUES`], 35
/// [`Subject::MovedTests`](crate::event::Subject::MovedTests), 36
/// [`Event::ProcessesLeft`], 37 added [`TaskCreated::after`] and
/// [`TaskState::Waiting`], 38 added [`Event::IssueChanged`] and
/// [`Event::IssueUpdated`], 39 added [`Event::AgentExtended`] and
/// [`Agent::kind`](crate::config::Agent::kind), 40 added
/// [`TaskCreated::priority`] and [`Event::Rescheduled`], 41 added
/// [`FileChange::is_new`](crate::event::FileChange::is_new) and
/// [`Protect::added`](crate::config::Protect::added), 42 added
/// [`Event::OperationRefused`], [`Event::SessionReported`], and
/// [`Event::AgentUnheard`], 43 added [`Event::StartConflicted`] and
/// [`WorktreeCreated::contains`](crate::event::WorktreeCreated::contains), 44 added
/// [`Event::ChangesTaken`], [`Event::UpdatePrepared`], and
/// [`SignalKind::EarlierTaskChanged`](crate::event::SignalKind::EarlierTaskChanged), 45
/// added [`Agent::sandbox`](crate::config::Agent::sandbox) and
/// [`AgentExtended::sandbox`](crate::event::AgentExtended::sandbox), 46 added
/// [`Event::UpdateConflicted`] and
/// [`Fault::EarlierConflict`](crate::fix::Fault::EarlierConflict), 47 added
/// [`SignalKind::TestFocused`](crate::event::SignalKind::TestFocused), 49 added the kind
/// `codex` and [`AgentUnheard::advice`](crate::event::AgentUnheard::advice), 50 made
/// [`OtherTask::task`](crate::event::OtherTask::task) optional, 51 added
/// [`TaskCreated::blocked_by`], [`Event::BlockersChanged`], and
/// [`KnownIssueState::NotPlanned`](crate::issue::known::KnownIssueState::NotPlanned), 53 added
/// [`Sandbox::write`](crate::config::Sandbox::write) and
/// [`Sandbox::localhost`](crate::config::Sandbox::localhost), 54 added
/// [`Event::PriorityChanged`] and
/// [`Rescheduled::sets_priority`](crate::event::Rescheduled::sets_priority), 57 added
/// [`StateChanged::usage_limit`](crate::event::StateChanged::usage_limit), and 58 added the
/// table `agreed_issues`,
/// [`IssueChange::needs_agreement`](crate::event::IssueChange::needs_agreement),
/// [`Subject::Refs`](crate::event::Subject::Refs), and
/// [`RefsChanged::heard`](crate::event::RefsChanged::heard).
///
/// Only a release raises it, once for everything that changed since the last one, see
/// `docs/releases.md`.
const VERSION: u32 = 58;

/// The oldest version that this nook reads. A database of it gets [`VERSION`] when it is
/// opened, so that an older nook refuses it from then on. The ones below 32 are those of
/// the databases that also had a table of the tasks. Nook was not released before, so it
/// does not read them. A later version must read those from 32 on.
const OLDEST: u32 = 32;

const EVENTS_OF_TASK: &str = "SELECT seq, task_id, kind, data, recorded_at FROM events \
                              WHERE task_id = ?1 ORDER BY seq";
const EVENTS_AFTER: &str = "SELECT seq, task_id, kind, data, recorded_at FROM events \
                            WHERE seq > ?1 ORDER BY seq LIMIT ?2";
const EVENTS_UP_TO: &str = "SELECT seq, task_id, kind, data, recorded_at FROM events \
                            WHERE seq <= ?1 ORDER BY seq";

/// Opens the event stores of the projects of one daemon. They know together what the tasks
/// are, and signal the same channel.
#[derive(Debug, Clone)]
pub struct Stores {
    nook: NookDir,
    /// Signaled after every commit that appended an event.
    recorded: watch::Sender<()>,
    tasks: Arc<Mutex<HashMap<ProjectName, Arc<Mutex<Folded>>>>>,
}

impl Stores {
    /// Stores in `nook`, of which none is open.
    #[must_use]
    pub fn new(nook: NookDir) -> Self {
        Self {
            nook,
            recorded: watch::Sender::new(()),
            tasks: Arc::default(),
        }
    }

    /// A channel that is signaled after every commit that appends an event, never before
    /// it. The receivers can then read what is new from the store.
    #[must_use]
    pub fn subscribe(&self) -> watch::Receiver<()> {
        self.recorded.subscribe()
    }

    /// Opens the database of `project`, creating it and its directory if they do not exist.
    /// A directory or file that this creates is readable by its owner only; the mode of an
    /// existing one is left as it is.
    ///
    /// # Errors
    ///
    /// Returns [`Error::EventStore`] if the directory or file cannot be created or SQLite
    /// fails. Also fails if another version of nook or another program made the database.
    pub fn open(&self, project: &ProjectName) -> Result<EventStore, Error> {
        let dir = self.nook.project_dir(project);
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&dir)
            .map_err(|source| Error::EventStore {
                what: format!("could not create {}", dir.display()),
                source: source.into(),
            })?;
        let path = self.nook.database(project);
        // Create the file first so that SQLite does not create it with the
        // permissions of the umask. Never open an existing one: closing any
        // descriptor of a file drops all POSIX locks that this process holds on
        // it, so SQLite would lose the locks of the other open stores, and
        // another process could then corrupt the database.
        match OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(&path)
        {
            Err(source) if source.kind() != io::ErrorKind::AlreadyExists => {
                return Err(Error::EventStore {
                    what: format!("could not create {}", path.display()),
                    source: source.into(),
                });
            }
            _ => {}
        }
        let conn = Connection::open(&path).in_db(&path)?;
        let folded = lock(&self.tasks)
            .entry(project.clone())
            .or_default()
            .clone();
        let mut store = EventStore {
            conn,
            path,
            recorded: self.recorded.clone(),
            folded,
        };
        store.configure().in_db(&store.path)?;
        store.create_schema()?;
        Ok(store)
    }
}

/// The event store of one project.
#[derive(Debug)]
pub struct EventStore {
    conn: Connection,
    path: PathBuf,
    recorded: watch::Sender<()>,
    folded: Arc<Mutex<Folded>>,
}

/// The tasks of a project as of the last event that was read.
#[derive(Debug, Clone, Default)]
struct Folded {
    /// The sequence number of that event, and when it was recorded. A database that took
    /// the place of this one does not have both.
    last: Option<(u64, i64)>,
    /// The highest task ID that an event has.
    last_task: Option<TaskId>,
    tasks: BTreeMap<TaskId, Task>,
    /// Why the project is stopped, if it is.
    stop: Option<Stop>,
}

impl Folded {
    /// The last event, or 0 if there is none.
    fn seq(&self) -> u64 {
        self.last.map_or(0, |(seq, _)| seq)
    }

    /// Takes in the events that were committed since, and the stop. The transaction that `conn`
    /// may have open must not have appended an event yet.
    fn catch_up(&mut self, conn: &Connection, path: &Path) -> Result<(), Error> {
        if let Some((seq, recorded_at)) = self.last {
            let is_there: bool = conn
                .query_row(
                    "SELECT EXISTS (SELECT 1 FROM events WHERE seq = ?1 AND recorded_at = ?2)",
                    params![seq, recorded_at],
                    |row| row.get(0),
                )
                .in_db(path)?;
            if !is_there {
                *self = Self::default();
            }
        }
        self.stop = stop::read(conn, path)?;
        self.take_all(conn, path, EVENTS_AFTER, params![self.seq(), -1])
    }

    /// Fails if the project is stopped and an agent or a gate would run because of one of the
    /// `events`.
    fn ensure_may_start(&self, events: &[Event]) -> Result<(), Error> {
        match &self.stop {
            Some(stop) if events.iter().any(lets_start) => {
                Err(Error::ProjectStopped { stop: stop.clone() })
            }
            _ => Ok(()),
        }
    }

    /// Takes in the events that the query `sql` selects with `params`, which come after the
    /// last one.
    fn take_all(
        &mut self,
        conn: &Connection,
        path: &Path,
        sql: &str,
        params: impl Params,
    ) -> Result<(), Error> {
        let mut is_arranged = true;
        let taken = each_event(conn, path, sql, params, |stored| {
            if self.take(&stored, path) {
                is_arranged = false;
            }
            Ok(())
        });
        // Also after an error, because the events before it are not read again.
        if !is_arranged {
            queue::arrange(&mut self.tasks);
        }
        taken
    }

    /// Takes in the next event, and returns whether the tasks have to be
    /// [arranged](queue::arrange) then. One that cannot be read is left out, so that the
    /// other tasks stay usable. If it changed the state of its task, that state is not
    /// known, which is an error of this task alone.
    fn take(&mut self, stored: &StoredEvent, path: &Path) -> bool {
        self.last = Some((stored.seq, stored.recorded_at));
        self.last_task = self.last_task.max(Some(stored.task));
        match stored.read(path) {
            Ok(recorded) => fold_unarranged(&mut self.tasks, &recorded),
            Err(error) => {
                tracing::error!(task = %stored.task, error = describe(&error), "left out an event");
                if stored.kind == "state_changed"
                    && let Some(task) = self.tasks.get_mut(&stored.task)
                {
                    task.lose_state(error.to_string());
                    return true;
                }
                false
            }
        }
    }

    /// The task `id`.
    fn task(&self, id: TaskId) -> Result<&Task, Error> {
        self.tasks.get(&id).ok_or(Error::TaskNotFound { id })
    }

    /// What keeps a task with this `scope` from starting now, besides the tasks that it needs
    /// and those that wait. `id` is the task, if it is there already.
    fn hold(&self, limits: &Limits, id: Option<TaskId>, scope: &[PathPattern]) -> Option<Hold> {
        if self.stop.is_some() {
            return Some(Hold::Stopped);
        }
        hold::by_limits(limits, &self.tasks, id).or_else(|| {
            let same_files = hold::same_files(&self.tasks, scope);
            (!same_files.is_empty()).then_some(Hold::SameFiles(same_files))
        })
    }

    /// What keeps a task that is requested now and [needs](Self::is_met) these from starting.
    /// A conversation waits only for those. Another task also waits if one that is no
    /// conversation has waited longer.
    fn hold_of_request(
        &self,
        limits: &Limits,
        id: Option<TaskId>,
        talks: bool,
        after: &[TaskId],
        blocked_by: &[Blocker],
        scope: &[PathPattern],
    ) -> Option<Hold> {
        if !self.is_met(after, blocked_by) {
            return Some(Hold::Others);
        }
        if talks {
            return None;
        }
        let comes_first = || self.queued().any(|task| !task.talks);
        { self.hold(limits, id, scope) }.or_else(|| comes_first().then_some(Hold::Others))
    }

    fn queued(&self) -> impl Iterator<Item = &Task> {
        let tasks = self.tasks.values();
        tasks.filter(|task| task.state == TaskState::Queued)
    }

    /// The [first](queue::rank) of the queued tasks that may start.
    fn next_to_start(&self, limits: &Limits) -> Option<&Task> {
        if self.stop.is_some() {
            return None;
        }
        let is_free = hold::by_limits(limits, &self.tasks, None).is_none();
        self.queued()
            .filter(|task| task.talks || (is_free && task.same_files().is_empty()))
            .filter(|task| self.is_met(&task.after, &task.blocked_by))
            .min_by_key(|task| queue::rank(task))
    }

    /// Whether nothing holds back a task for which the user named the tasks in `after`, and
    /// whose issue `blocked_by` blocks.
    fn is_met(&self, after: &[TaskId], blocked_by: &[Blocker]) -> bool {
        is_met(after, blocked_by, |id| {
            self.tasks.get(&id).map(|task| task.state)
        })
    }

    /// The circle that there would be if the task `id` needed the tasks in `after`.
    fn circle(&self, id: TaskId, after: &[TaskId]) -> Option<String> {
        let needs_of = |id| self.tasks.get(&id).map_or_default(Task::needs);
        dependency::circle_of_tasks(id, after, needs_of)
    }

    /// Fails unless the task `id` can need the tasks in `after`.
    fn ensure_can_need(&self, id: TaskId, after: &[TaskId]) -> Result<(), Error> {
        if let Some(circle) = self.circle(id, after) {
            return Err(Error::other(format!(
                "the tasks would wait for each other in a circle: {circle}"
            )));
        }
        after.iter().try_for_each(|&id| self.task(id).map(|_| ()))
    }

    /// What `events` of the task `id` mean for those that wait or are queued: one that
    /// waits is queued once all that it needs is done and does not conflict, and one that is
    /// queued waits again if a part of that is not done anymore.
    fn settle(&self, id: TaskId, events: &[Event]) -> Result<Vec<(TaskId, Event)>, Error> {
        let (mut new_state, mut new_conflict) = (None, None);
        let (mut new_after, mut new_blockers) = (None, None);
        for event in events {
            match event {
                Event::StateChanged(change) => new_state = Some(change.to),
                Event::Rescheduled(rescheduled) => new_after = Some(&rescheduled.after),
                Event::BlockersChanged(changed) => new_blockers = Some(&changed.blocked_by),
                Event::StartConflicted(conflict) => new_conflict = Some(conflict),
                _ => {}
            }
        }
        if new_state.is_none() && new_after.is_none() && new_blockers.is_none() {
            return Ok(Vec::new());
        }
        let state_of = |other: TaskId| {
            let state = self.tasks.get(&other).map(|task| task.state);
            new_state.filter(|_| other == id).or(state)
        };
        let now = |other: TaskId| {
            let commit = self.tasks.get(&other)?.commit.as_deref();
            Some((state_of(other)?, commit))
        };
        let mut settled = Vec::new();
        for task in self.tasks.values() {
            let state = state_of(task.id).unwrap_or(task.state);
            let after = { new_after.filter(|_| task.id == id) }.unwrap_or(&task.after);
            let blocked_by = { new_blockers.filter(|_| task.id == id) }.unwrap_or(&task.blocked_by);
            let is_met = is_met(after, blocked_by, state_of);
            let conflict = { new_conflict.filter(|_| task.id == id) }.or_else(|| task.conflict());
            let is_solved = conflict
                .is_none_or(|conflict| !conflict.holds(&dependency::needs(after, blocked_by), now));
            let (trigger, reason) = match state {
                TaskState::Waiting if is_met && is_solved => {
                    (Trigger::DependenciesMet, "every task that it needs is done")
                }
                TaskState::Queued if !is_met => {
                    (Trigger::DependencyOpen, "a task that it needs is not done")
                }
                _ => continue,
            };
            let change = StateChanged::new(state, trigger, reason.to_owned())?;
            settled.push((task.id, Event::StateChanged(change)));
        }
        Ok(settled)
    }

    /// The ID that the next new task gets.
    fn next_id(&self) -> TaskId {
        let id = self.last_task.map_or(1, |last| last.get() + 1);
        TaskId::new(id).expect("it is not 0")
    }

    /// Fails if the path of the worktree is not UTF-8, and if a task that has not been closed
    /// uses the branch or the worktree.
    fn ensure_can_create(&self, created: &TaskCreated) -> Result<(), Error> {
        if created.worktree.to_str().is_none() {
            return Err(Error::non_utf8_path(&created.worktree));
        }
        self.ensure_not_in_use(&created.branch, &created.worktree)
    }

    /// Fails if a task that has not been closed uses `branch` or `worktree`.
    fn ensure_not_in_use(&self, branch: &str, worktree: &Path) -> Result<(), Error> {
        let mut open = self.tasks.values().filter(|task| !task.state.is_closed());
        let Some(task) = open.find(|task| task.branch == branch || task.worktree == worktree)
        else {
            return Ok(());
        };
        let used = if task.branch == branch {
            format!("branch {branch:?}")
        } else {
            format!("worktree {}", worktree.display())
        };
        Err(Error::other(format!(
            "the {used} is already used by task {}",
            task.id
        )))
    }
}

/// Whether nothing holds back a task for which the user named the tasks in `after`, and whose
/// issue `blocked_by` blocks, if `state_of` gives the states of the others.
fn is_met(
    after: &[TaskId],
    blocked_by: &[Blocker],
    state_of: impl Fn(TaskId) -> Option<TaskState>,
) -> bool {
    let needs = dependency::needs(after, blocked_by);
    dependency::holders(&needs, state_of).next().is_none() && !blocked_by.iter().any(Blocker::holds)
}

impl EventStore {
    /// Opens the database of `project` on its own, as [`Stores::open`] does.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Stores::open`].
    pub fn open(nook: &NookDir, project: &ProjectName) -> Result<Self, Error> {
        Stores::new(nook.clone()).open(project)
    }

    fn configure(&self) -> rusqlite::Result<()> {
        self.conn.busy_timeout(BUSY_TIMEOUT)?;
        // SQLite does not call the busy handler when another connection is
        // setting up the WAL, which it does whenever the last connection of a
        // database has closed and a new one opens. Opens at the same moment,
        // such as a subscription's and the scheduler's, would then fail.
        let deadline = Instant::now() + BUSY_TIMEOUT;
        let mode: String = loop {
            let switched = self
                .conn
                .pragma_update_and_check(None, "journal_mode", "wal", |row| row.get(0));
            match switched {
                Err(rusqlite::Error::SqliteFailure(error, _))
                    if error.code == ErrorCode::DatabaseBusy && Instant::now() < deadline =>
                {
                    thread::sleep(WAL_RETRY);
                }
                other => break other?,
            }
        };
        if mode != "wal" {
            tracing::warn!(
                database = %self.path.display(),
                mode,
                "could not switch the database to WAL mode"
            );
        }
        self.conn.pragma_update(None, "synchronous", "full")
    }

    /// Creates the schema in a database that is empty, and gives one of an older version
    /// that this nook reads the current one.
    fn create_schema(&mut self) -> Result<(), Error> {
        let path = &self.path;
        // Looks first, so that a database that has it is opened without waiting for the
        // write lock.
        if version_of(&self.conn, path)? == Some(VERSION) {
            return self.conn.execute_batch(LATER).in_db(path);
        }
        let tx = begin(&mut self.conn).in_db(path)?;
        // Another connection may have created it meanwhile.
        match version_of(&tx, path)? {
            Some(VERSION) => return Ok(()),
            Some(_) => {}
            None => tx.execute_batch(SCHEMA).in_db(path)?,
        }
        tx.execute_batch(ISSUES).in_db(path)?;
        tx.execute_batch(LATER).in_db(path)?;
        tx.pragma_update(None, "user_version", VERSION)
            .in_db(path)?;
        tx.commit().in_db(path)
    }

    /// What the tasks are now.
    fn folded(&self) -> Result<MutexGuard<'_, Folded>, Error> {
        let mut folded = lock(&self.folded);
        folded.catch_up(&self.conn, &self.path)?;
        Ok(folded)
    }

    /// Appends the events that `decide` returns for a task, and returns the task as it is
    /// then, or `None` if it returns no task.
    ///
    /// The events are committed together, and nothing is recorded between what `decide` is
    /// given and them. So of two requests that need the same state only one gets it.
    ///
    /// What they mean for the tasks that need this one is committed with them. So no caller
    /// can forget it, and a daemon that starts has nothing to make up for. If they end a run,
    /// the [refs](refs_read) that it read are removed with them.
    ///
    /// Whatever starts an agent or a gate records it here first, so this is where a stopped
    /// project refuses it.
    fn append(
        &mut self,
        decide: impl FnOnce(&Folded) -> Result<Option<(TaskId, Vec<Event>)>, Error>,
    ) -> Result<Option<Task>, Error> {
        let path = &self.path;
        let tx = begin(&mut self.conn).in_db(path)?;
        let (id, events, mut task) = {
            let mut folded = lock(&self.folded);
            folded.catch_up(&tx, path)?;
            let Some((id, events)) = decide(&folded)? else {
                return Ok(None);
            };
            folded.ensure_may_start(&events)?;
            let settled = folded.settle(id, &events)?;
            let events = events.into_iter().map(|event| (id, event));
            let events: Vec<_> = events.chain(settled).collect();
            (id, events, folded.tasks.get(&id).cloned())
        };
        let mut appended = Vec::new();
        for (of, event) in events {
            let recorded = insert(&tx, of, event).in_db(path)?;
            if of == id {
                task = Task::after(task, &recorded);
            }
            appended.push(recorded);
        }
        if task.as_ref().is_some_and(|task| task.state.is_pending()) {
            // What holds it back and when it is its turn comes from the other tasks.
            let mut tasks = lock(&self.folded).tasks.clone();
            for event in &appended {
                fold(&mut tasks, event);
            }
            task = tasks.remove(&id);
        }
        if task.as_ref().is_some_and(|task| !task.state.is_active()) {
            refs_read::forget(&tx, path, id)?;
        }
        tx.commit().in_db(path)?;
        self.recorded.send_replace(());
        Ok(task)
    }

    /// Creates a task with the next task ID. `init` is given that ID and
    /// returns the task's branch, worktree and initial state, so that the
    /// branch and worktree can be named after the ID.
    ///
    /// The worktree path is compared as it is given, so callers must build it
    /// the same way every time, from [`NookDir::worktrees`].
    ///
    /// # Errors
    ///
    /// Returns [`Error::EventStore`] if SQLite fails. Also fails if the worktree path
    /// is not UTF-8, or a task that has not been closed already uses the branch or the
    /// worktree.
    pub fn create_task(&mut self, init: impl FnOnce(TaskId) -> TaskCreated) -> Result<Task, Error> {
        self.create(|_, id| Ok(init(id)))
    }

    /// Creates a task that needs the tasks in `after` and is expected to change the files in
    /// `scope`, like [`EventStore::create_task`], and decides in the same transaction whether
    /// it may start. `init` is also given [`Trigger::RunWaiting`] if one of those tasks is not
    /// done. It is given [`Trigger::Run`] if the task `talks`, or if nothing holds it back
    /// and no task is queued, and otherwise [`Trigger::RunAtLimit`] with what holds it back,
    /// so a new task never overtakes a queued one.
    ///
    /// # Errors
    ///
    /// Returns the error of `init` and the errors of
    /// [`EventStore::create_task`]. Also fails if one of the tasks in `after` does not
    /// exist, and if tasks would need each other.
    pub fn request_task(
        &mut self,
        limits: &Limits,
        talks: bool,
        after: &[TaskId],
        scope: &[PathPattern],
        init: impl FnOnce(TaskId, Trigger, Option<Hold>) -> Result<TaskCreated, Error>,
    ) -> Result<Task, Error> {
        self.request_blocked_task(limits, talks, after, &[], scope, init)
    }

    /// Creates a task like [`EventStore::request_task`] whose issue `blocked_by` blocks. It
    /// waits for them too.
    pub(crate) fn request_blocked_task(
        &mut self,
        limits: &Limits,
        talks: bool,
        after: &[TaskId],
        blocked_by: &[Blocker],
        scope: &[PathPattern],
        init: impl FnOnce(TaskId, Trigger, Option<Hold>) -> Result<TaskCreated, Error>,
    ) -> Result<Task, Error> {
        self.create(|tasks, id| {
            tasks.ensure_can_need(id, after)?;
            let hold = tasks.hold_of_request(limits, None, talks, after, blocked_by, scope);
            let trigger = if !tasks.is_met(after, blocked_by) {
                Trigger::RunWaiting
            } else if hold.is_none() {
                Trigger::Run
            } else {
                Trigger::RunAtLimit
            };
            Ok(TaskCreated {
                interactive: talks,
                after: after.to_vec(),
                blocked_by: blocked_by.to_vec(),
                scope: scope.to_vec(),
                ..init(id, trigger, hold)?
            })
        })
    }

    fn create(
        &mut self,
        init: impl FnOnce(&Folded, TaskId) -> Result<TaskCreated, Error>,
    ) -> Result<Task, Error> {
        let task = self.append(|tasks| {
            let id = tasks.next_id();
            let created = init(tasks, id)?;
            tasks.ensure_can_create(&created)?;
            Ok(Some((id, vec![Event::TaskCreated(created)])))
        })?;
        Ok(task.expect("the task was created"))
    }

    /// Changes the priority of a task that waits to start, what it waits for, or its agent,
    /// which has to be one that can run it. The task is queued in the same transaction if all
    /// that it still needs is done, and waits again if something is not. Nothing is recorded if
    /// that is how the task already is, unless `change` names the priority that the task has
    /// from a label, which then stays.
    ///
    /// # Errors
    ///
    /// Returns [`Error::TaskNotFound`] if there is no such task or one that it is to wait
    /// for does not exist, and [`Error::EventStore`] if SQLite fails. Also fails if the task
    /// does not wait to start, if it does not need a task that is to be taken away, and if
    /// tasks would need each other.
    pub fn reschedule(&mut self, id: TaskId, change: &Reschedule) -> Result<Task, Error> {
        let has_other_agent = match change.agent.as_deref() {
            Some(agent) => self.history(id)?.agent() != Some(agent),
            None => false,
        };
        let changed = self.append(|tasks| {
            let task = tasks.task(id)?;
            let new = change.of(task)?;
            tasks.ensure_can_need(id, &change.after)?;
            let is_changed = (task.priority, &task.after) != (new.priority, &new.after)
                || has_other_agent
                || (new.sets_priority && task.priority_from == PrioritySource::Labels);
            Ok(is_changed.then(|| (id, vec![Event::Rescheduled(new)])))
        })?;
        changed.map_or_else(|| self.task(id), Ok)
    }

    /// Records which issues block that of the task `id`, if the task still
    /// [follows](Task::follows_blockers) them. It starts to wait or stops as in
    /// [`EventStore::reschedule`]. If tasks would need each other then, nothing is recorded,
    /// and the circle is returned.
    pub(crate) fn record_blockers(
        &mut self,
        id: TaskId,
        blocked_by: Vec<Blocker>,
    ) -> Result<Option<String>, Error> {
        let mut circle = None;
        self.append(|tasks| {
            if !tasks.task(id)?.follows_blockers() {
                return Ok(None);
            }
            circle = tasks.circle(id, &dependency::needs(&[], &blocked_by));
            let changed = Event::BlockersChanged(BlockersChanged { blocked_by });
            Ok(circle.is_none().then(|| (id, vec![changed])))
        })?;
        Ok(circle)
    }

    /// Moves the queued task that is [first](queue::rank) to Preparing and returns
    /// it, or returns `None` if none may start. While one of the `limits` is reached, only a
    /// conversation may, and so it is for a task that may change the same files as one that
    /// runs. No task may while one that it needs is not done.
    ///
    /// All of it is decided in the transaction that changes the state, so callers
    /// on other connections cannot exceed the limits of the project together, and a task that
    /// is cancelled meanwhile is not started.
    ///
    /// # Errors
    ///
    /// Returns [`Error::EventStore`] if SQLite fails.
    pub fn start_next(&mut self, limits: &Limits) -> Result<Option<Task>, Error> {
        self.append(|tasks| {
            let next = tasks.next_to_start(limits);
            let start = |task: &Task| {
                let reason = if task.talks {
                    "a conversation needs no slot"
                } else {
                    "a slot became free"
                };
                let change = StateChanged::new(task.state, Trigger::SlotFreed, reason.to_owned())?;
                Ok((task.id, vec![Event::StateChanged(change)]))
            };
            next.map(start).transpose()
        })
    }

    /// Moves a task from `change.from` to `change.to`.
    ///
    /// The store does not judge whether the transition is allowed; it only
    /// checks that the task is still in `change.from`, so that a change made
    /// from an outdated view of the task is rejected.
    ///
    /// # Errors
    ///
    /// Returns [`Error::TaskNotFound`] if there is no such task,
    /// [`Error::ProjectStopped`] if an agent or a gate would start in a stopped project, and
    /// [`Error::EventStore`] if SQLite fails. Also fails if the task is not in
    /// `change.from`, or if a closed task would become active while another active task
    /// uses its branch or worktree.
    pub fn change_state(&mut self, id: TaskId, change: StateChanged) -> Result<Task, Error> {
        self.change_state_within(id, Vec::new(), |_| Ok(change))
    }

    /// Moves a task like [`EventStore::change_state`], and checks in the same
    /// transaction that nothing holds it back before it moves. The `events` come before the
    /// change.
    ///
    /// # Errors
    ///
    /// Returns [`Error::HeldBack`] if one of the `limits` is reached or a task runs that may
    /// change the same files, and fails as [`EventStore::change_state`] does, also if the
    /// project is stopped.
    pub fn change_state_in_slot(
        &mut self,
        id: TaskId,
        events: Vec<Event>,
        change: StateChanged,
        limits: &Limits,
    ) -> Result<Task, Error> {
        self.change_state_within(id, events, |tasks| {
            let hold = tasks.hold(limits, Some(id), &tasks.task(id)?.scope);
            match hold {
                // The error for that says how to start the project again.
                None | Some(Hold::Stopped) => Ok(change),
                Some(hold) => Err(Error::HeldBack { hold }),
            }
        })
    }

    /// Moves a task that has ended like [`EventStore::change_state`], and decides
    /// in the same transaction whether it may start, as
    /// [`EventStore::request_task`] does. `talks` is whether the new run is a
    /// conversation, and `init` is given what keeps it from starting, if anything does.
    ///
    /// # Errors
    ///
    /// Returns the error of `init` and the errors of
    /// [`EventStore::change_state`].
    pub fn request_retry(
        &mut self,
        id: TaskId,
        limits: &Limits,
        talks: bool,
        init: impl FnOnce(Option<Hold>) -> Result<StateChanged, Error>,
    ) -> Result<Task, Error> {
        self.change_state_within(id, Vec::new(), |tasks| {
            let Task {
                after,
                blocked_by,
                scope,
                ..
            } = tasks.task(id)?;
            init(tasks.hold_of_request(limits, Some(id), talks, after, blocked_by, scope))
        })
    }

    /// Appends `events` and after them the change of the state that `init` returns.
    fn change_state_within(
        &mut self,
        id: TaskId,
        mut events: Vec<Event>,
        init: impl FnOnce(&Folded) -> Result<StateChanged, Error>,
    ) -> Result<Task, Error> {
        let task = self.append(|tasks| {
            let task = tasks.task(id)?;
            let change = init(tasks)?;
            if task.state != change.from {
                return Err(Error::other(format!(
                    "task {id} is {}, not {}",
                    task.state, change.from
                )));
            }
            if task.state.is_closed() && !change.to.is_closed() {
                tasks.ensure_not_in_use(&task.branch, &task.worktree)?;
            }
            events.push(Event::StateChanged(change));
            Ok(Some((id, events)))
        })?;
        Ok(task.expect("the task is there"))
    }

    /// Appends an event that does not change the state of the task.
    pub(crate) fn record(&mut self, id: TaskId, event: Event) -> Result<(), Error> {
        self.record_if(id, vec![event], |_| true)
    }

    /// Appends events in one transaction, if `may` allows it for the task as it is then. If
    /// one of them changes the state, `may` has to check the state that it starts from.
    pub(crate) fn record_if(
        &mut self,
        id: TaskId,
        events: Vec<Event>,
        may: impl FnOnce(&Task) -> bool,
    ) -> Result<(), Error> {
        self.append(|tasks| Ok(may(tasks.task(id)?).then_some((id, events))))?;
        Ok(())
    }

    /// The current state of a task.
    ///
    /// # Errors
    ///
    /// Returns [`Error::TaskNotFound`] if there is no such task and
    /// [`Error::EventStore`] if SQLite fails.
    pub fn task(&self, id: TaskId) -> Result<Task, Error> {
        self.folded()?.task(id).cloned()
    }

    /// Whether a task is queued.
    ///
    /// # Errors
    ///
    /// Returns [`Error::EventStore`] if SQLite fails.
    pub fn has_queued(&self) -> Result<bool, Error> {
        Ok(self.folded()?.queued().next().is_some())
    }

    /// The current state of every task, ordered by ID.
    ///
    /// # Errors
    ///
    /// Returns [`Error::EventStore`] if SQLite fails.
    pub fn tasks(&self) -> Result<Vec<Task>, Error> {
        Ok(self.folded()?.tasks.values().cloned().collect())
    }

    /// Every event of a task, oldest first. A task that does not exist has
    /// no events.
    ///
    /// # Errors
    ///
    /// Returns [`Error::EventStore`] if SQLite fails. Also fails if a stored event
    /// cannot be read.
    pub fn events(&self, id: TaskId) -> Result<Vec<RecordedEvent>, Error> {
        read_events(&self.conn, &self.path, EVENTS_OF_TASK, [id])
    }

    /// At most `limit` events of the project that come after the event `seq`,
    /// oldest first. Use 0 for `seq` to start at the first event.
    ///
    /// # Errors
    ///
    /// Returns [`Error::EventStore`] if SQLite fails. Also fails if a stored event
    /// cannot be read.
    pub fn events_after(&self, seq: u64, limit: usize) -> Result<Vec<RecordedEvent>, Error> {
        read_events(&self.conn, &self.path, EVENTS_AFTER, params![seq, limit])
    }

    /// The sequence number of the last event, or 0 if there is none.
    ///
    /// # Errors
    ///
    /// Returns [`Error::EventStore`] if SQLite fails.
    pub fn last_seq(&self) -> Result<u64, Error> {
        Ok(self.folded()?.seq())
    }

    /// Every task as it was after the event `seq`, by its ID.
    ///
    /// # Errors
    ///
    /// Returns [`Error::EventStore`] if SQLite fails.
    pub(crate) fn tasks_after(&self, seq: u64) -> Result<BTreeMap<TaskId, Task>, Error> {
        let mut folded = Folded::default();
        folded.take_all(&self.conn, &self.path, EVENTS_UP_TO, [seq])?;
        Ok(folded.tasks)
    }

    /// The last event and every task as of it.
    ///
    /// # Errors
    ///
    /// Returns [`Error::EventStore`] if SQLite fails.
    pub fn snapshot(&self) -> Result<Snapshot, Error> {
        let folded = self.folded()?;
        Ok(Snapshot {
            seq: folded.seq(),
            tasks: folded.tasks.values().cloned().collect(),
        })
    }

    /// How many slots are in use: the number of tasks in Preparing, Running, or Verifying
    /// that are no conversations.
    ///
    /// # Errors
    ///
    /// Returns [`Error::EventStore`] if SQLite fails.
    pub fn used_slots(&self) -> Result<u32, Error> {
        let used = hold::used_slots(&self.folded()?.tasks);
        Ok(u32::try_from(used).unwrap_or(u32::MAX))
    }

    /// What keeps the queued task `id` from starting besides the tasks that it needs, if
    /// anything does.
    ///
    /// # Errors
    ///
    /// Returns [`Error::TaskNotFound`] if there is no such task and
    /// [`Error::EventStore`] if SQLite fails.
    pub(crate) fn hold(&self, limits: &Limits, id: TaskId) -> Result<Option<Hold>, Error> {
        let folded = self.folded()?;
        let task = folded.task(id)?;
        let hold = folded.hold(limits, Some(id), &task.scope);
        // A stop is all that holds back a conversation.
        Ok(hold.filter(|hold| !task.talks || *hold == Hold::Stopped))
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The version of the schema that the database has, or `None` if it is empty.
///
/// # Errors
///
/// Fails if a version of nook that this one does not read, or another program, made the
/// database.
fn version_of(conn: &Connection, path: &Path) -> Result<Option<u32>, Error> {
    let (version, content): (u32, u32) = conn
        .query_row(
            "SELECT user_version, (SELECT count(*) FROM sqlite_schema) FROM pragma_user_version",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .in_db(path)?;
    let database = path.display();
    match version {
        OLDEST..=VERSION => Ok(Some(version)),
        0 if content == 0 => Ok(None),
        0 => Err(Error::other(format!(
            "the database {database} was not made by nook{}",
            start_again(path)
        ))),
        1..OLDEST => Err(Error::other(format!(
            "the database {database} was made by an older nook, whose tasks this one cannot read{}",
            start_again(path)
        ))),
        _ => Err(Error::other(format!(
            "the database {database} has schema version {version}, but this nook supports up to \
             {VERSION}; upgrade nook"
        ))),
    }
}

/// Starts a transaction that no other connection writes during.
fn begin(conn: &mut Connection) -> rusqlite::Result<Transaction<'_>> {
    conn.transaction_with_behavior(TransactionBehavior::Immediate)
}

/// Appends `event` to the events of task `id`.
fn insert(tx: &Transaction<'_>, id: TaskId, event: Event) -> rusqlite::Result<RecordedEvent> {
    let recorded_at = to_millis(SystemTime::now());
    let (kind, data) =
        encode(&event).map_err(|error| rusqlite::Error::ToSqlConversionFailure(error.into()))?;
    let seq = tx.query_row(
        "INSERT INTO events (task_id, kind, data, recorded_at) VALUES (?1, ?2, ?3, ?4) \
         RETURNING seq",
        params![id, kind, data, recorded_at],
        |row| row.get(0),
    )?;
    Ok(RecordedEvent {
        seq,
        task: id,
        recorded_at: from_millis(recorded_at),
        event,
    })
}

/// Splits an event into its kind and its data as JSON text.
fn encode(event: &Event) -> serde_json::Result<(String, String)> {
    let Value::Object(mut object) = serde_json::to_value(event)? else {
        unreachable!("events are adjacently tagged, so they serialize to objects");
    };
    let Some(Value::String(kind)) = object.remove("kind") else {
        unreachable!("events are adjacently tagged, so they have a kind");
    };
    let data = object.remove("data").unwrap_or(Value::Null).to_string();
    Ok((kind, data))
}

/// Joins a kind and its data back into an event.
fn decode(kind: &str, data: &str) -> serde_json::Result<Event> {
    let kind = Value::from(kind);
    serde_json::from_str(&format!(r#"{{"kind":{kind},"data":{data}}}"#))
}

/// A row of the table of events, whose event may not be readable.
struct StoredEvent {
    seq: u64,
    task: TaskId,
    kind: String,
    data: String,
    recorded_at: i64,
}

impl StoredEvent {
    fn read(&self, path: &Path) -> Result<RecordedEvent, Error> {
        let event = decode(&self.kind, &self.data).map_err(|source| {
            let (seq, database) = (self.seq, path.display());
            let advice = start_again(path);
            Error::failed(
                format!("event {seq} in {database} is not valid{advice}"),
                source,
            )
        })?;
        Ok(RecordedEvent {
            seq: self.seq,
            task: self.task,
            recorded_at: from_millis(self.recorded_at),
            event,
        })
    }
}

/// Gives `take` the events that the query `sql` selects with `params`, in the order of the
/// query, which is that of their sequence numbers.
fn each_event(
    conn: &Connection,
    path: &Path,
    sql: &str,
    params: impl Params,
    mut take: impl FnMut(StoredEvent) -> Result<(), Error>,
) -> Result<(), Error> {
    let mut statement = conn.prepare(sql).in_db(path)?;
    let rows = statement
        .query_map(params, |row| {
            Ok(StoredEvent {
                seq: row.get(0)?,
                task: row.get(1)?,
                kind: row.get(2)?,
                data: row.get(3)?,
                recorded_at: row.get(4)?,
            })
        })
        .in_db(path)?;
    for row in rows {
        take(row.in_db(path)?)?;
    }
    Ok(())
}

fn read_events(
    conn: &Connection,
    path: &Path,
    sql: &str,
    params: impl Params,
) -> Result<Vec<RecordedEvent>, Error> {
    let mut events = Vec::new();
    each_event(conn, path, sql, params, |stored| {
        events.push(stored.read(path)?);
        Ok(())
    })?;
    Ok(events)
}

trait InDatabase<T> {
    /// Attaches the database path to a SQLite error.
    fn in_db(self, path: &Path) -> Result<T, Error>;
}

impl<T> InDatabase<T> for rusqlite::Result<T> {
    fn in_db(self, path: &Path) -> Result<T, Error> {
        self.map_err(|source| Error::EventStore {
            what: format!(
                "could not access the database {}{}",
                path.display(),
                if_unreadable(&source, path)
            ),
            source: source.into(),
        })
    }
}

/// The advice about an error that trying again does not end, or nothing for another one,
/// such as a full disk.
fn if_unreadable(source: &rusqlite::Error, database: &Path) -> String {
    let is_unreadable = matches!(
        source.sqlite_error_code(),
        Some(ErrorCode::NotADatabase | ErrorCode::DatabaseCorrupt)
    );
    if is_unreadable {
        start_again(database)
    } else {
        String::new()
    }
}

/// The whole directory is moved, because SQLite would use the other files of the old
/// database for a new one, and the logs in it are those of the old tasks.
fn start_again(database: &Path) -> String {
    let dir = database.parent().unwrap_or(database);
    format!(
        "; to start again without its tasks, run `nook daemon stop` and move {} away, which leaves \
         every branch",
        dir.display()
    )
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroUsize;
    use std::os::unix::fs::PermissionsExt;
    use std::path::{Path, PathBuf};
    use std::time::Duration;

    use tokio::sync::watch;

    use super::fixture::{Fixture, change, created};
    use super::{EVENTS_OF_TASK, EventStore, OLDEST, SCHEMA, Stores, VERSION};
    use crate::Error;
    use crate::config::OnFail;
    use crate::dependency::Holder;
    use crate::event::{
        AgentPrompted, CheckOutcome, CheckResult, CheckStarted, CommitRecorded, CopiedFile,
        DiffSummary, Event, FileChange, HeardOfRefs, RefChange, RefsChanged, SharedLink,
        TaskCreated, WorktreePrepared,
    };
    use crate::hold::Limits;
    use crate::issue::event::samples::sample_blockers;
    use crate::queue::{Priority, Reschedule};
    use crate::task::{TaskId, TaskState};

    const ONE_SLOT: &Limits = &Limits::new(NonZeroUsize::MIN);

    fn check(name: &str, outcome: CheckOutcome) -> CheckResult {
        CheckResult {
            name: name.to_owned(),
            on_fail: OnFail::Fail,
            outcome,
            exit_code: match outcome {
                CheckOutcome::Passed => Some(0),
                CheckOutcome::Failed => Some(1),
                CheckOutcome::TimedOut => None,
            },
            duration: Duration::from_millis(1234),
            commit: "c0ffee".to_owned(),
            config_commit: "ba5e".to_owned(),
            env_hash: "e1".to_owned(),
            timeout: None,
            taken_from: None,
        }
    }

    fn started(name: &str, number: u32, total: u32) -> CheckStarted {
        CheckStarted {
            name: name.to_owned(),
            number,
            total,
        }
    }

    #[test]
    fn task_ids_are_sequential_and_name_their_branches() {
        let fixture = Fixture::new();
        // Two connections, as the daemon and the CLI would have.
        let spawn = |mut store: EventStore| {
            std::thread::spawn(move || {
                for _ in 0..10 {
                    store
                        .create_task(|id| created(&format!("nook/{id}")))
                        .unwrap();
                }
                store
            })
        };
        let first = spawn(fixture.open());
        let second = spawn(fixture.open());
        let store = first.join().unwrap();
        second.join().unwrap();

        let tasks = store.tasks().unwrap();
        let ids: Vec<u64> = tasks.iter().map(|task| task.id.get()).collect();
        assert_eq!(ids, (1..=20).collect::<Vec<_>>());
        for task in tasks {
            assert_eq!(task.branch, format!("nook/{}", task.id));
            assert_eq!(
                task.worktree,
                PathBuf::from(format!("/n/worktrees/app/nook-{}", task.id))
            );
        }
    }

    #[test]
    fn non_utf8_worktree_is_rejected() {
        use std::ffi::OsStr;
        use std::os::unix::ffi::OsStrExt;

        let fixture = Fixture::new();
        let mut store = fixture.open();
        let mut bad = created("nook/1");
        bad.worktree = PathBuf::from(OsStr::from_bytes(b"/n/\xff"));
        let error = store.create_task(|_| bad).unwrap_err();
        assert_eq!(error.to_string(), "the path /n/\u{fffd} is not valid UTF-8");
        assert_eq!(store.tasks().unwrap(), []);
    }

    #[test]
    fn task_maps_its_id_to_its_branch_and_worktree() {
        let fixture = Fixture::new();
        let mut store = fixture.open();
        let task = store.create_task(|_| created("feature/login")).unwrap();
        drop(store);

        let store = fixture.open();
        let found = store.task(task.id).unwrap();
        assert_eq!(found, task);
        assert_eq!(found.branch, "feature/login");
        assert_eq!(
            found.worktree,
            PathBuf::from("/n/worktrees/app/feature-login")
        );
        assert_eq!(found.state, TaskState::Preparing);
        assert_eq!(found.reason, "started");
    }

    #[test]
    fn state_changes_update_the_current_state() {
        let fixture = Fixture::new();
        let mut store = fixture.open();
        let id = store.create_task(|_| created("nook/1")).unwrap().id;
        store
            .change_state(
                id,
                change(TaskState::Preparing, TaskState::Running, "ready"),
            )
            .unwrap();
        let task = store
            .change_state(
                id,
                change(TaskState::Running, TaskState::Error, "agent timed out"),
            )
            .unwrap();
        assert_eq!(task.state, TaskState::Error);
        assert_eq!(task.reason, "agent timed out");
        assert_eq!(store.task(id).unwrap(), task);
    }

    #[test]
    fn state_change_from_a_stale_state_is_rejected() {
        let fixture = Fixture::new();
        let mut store = fixture.open();
        let id = store.create_task(|_| created("nook/1")).unwrap().id;
        let error = store
            .change_state(
                id,
                change(TaskState::Running, TaskState::Verifying, "exited"),
            )
            .unwrap_err();
        assert_eq!(error.to_string(), "task 1 is preparing, not running");
        assert_eq!(store.events(id).unwrap().len(), 1);
    }

    #[test]
    fn events_for_a_missing_task_are_rejected() {
        let fixture = Fixture::new();
        let mut store = fixture.open();
        let missing = TaskId::new(7).unwrap();
        assert!(matches!(
            store.change_state(
                missing,
                change(TaskState::Queued, TaskState::Preparing, "slot")
            ),
            Err(Error::TaskNotFound { .. })
        ));
        assert!(matches!(
            store.record_check(missing, check("test", CheckOutcome::Passed)),
            Err(Error::TaskNotFound { .. })
        ));
        assert!(matches!(
            store.task(missing),
            Err(Error::TaskNotFound { .. })
        ));
        assert_eq!(store.events(missing).unwrap(), []);
    }

    #[test]
    fn active_branch_and_worktree_cannot_be_reused() {
        let fixture = Fixture::new();
        let mut store = fixture.open();
        let first = store.create_task(|_| created("nook/x")).unwrap();

        let error = store.create_task(|_| created("nook/x")).unwrap_err();
        assert_eq!(
            error.to_string(),
            "the branch \"nook/x\" is already used by task 1"
        );
        let mut same_dir = created("nook-x");
        same_dir.worktree = first.worktree.clone();
        let error = store.create_task(|_| same_dir.clone()).unwrap_err();
        assert_eq!(
            error.to_string(),
            format!(
                "the worktree {} is already used by task 1",
                first.worktree.display()
            )
        );
    }

    #[test]
    fn cleaned_task_frees_its_branch_and_worktree() {
        let fixture = Fixture::new();
        let mut store = fixture.open();
        let first = store.create_task(|_| created("nook/x")).unwrap();
        store
            .change_state(
                first.id,
                change(TaskState::Preparing, TaskState::Error, "setup failed"),
            )
            .unwrap();
        store
            .change_state(
                first.id,
                change(TaskState::Error, TaskState::Cleaned, "cleaned"),
            )
            .unwrap();
        let second = store.create_task(|_| created("nook/x")).unwrap();
        assert_eq!(second.id.get(), 2);
        assert_eq!(second.worktree, first.worktree);
        let error = store.create_task(|_| created("nook/x")).unwrap_err();
        assert_eq!(
            error.to_string(),
            "the branch \"nook/x\" is already used by task 2"
        );

        // The cleaned task cannot become active while the branch is taken.
        let error = store
            .change_state(
                first.id,
                change(TaskState::Cleaned, TaskState::Queued, "retried"),
            )
            .unwrap_err();
        assert_eq!(
            error.to_string(),
            "the branch \"nook/x\" is already used by task 2"
        );
    }

    #[test]
    fn an_event_that_cannot_be_read_refuses_only_its_own_task() {
        let fixture = Fixture::new();
        let mut store = fixture.open();
        let mut unreadable = |kind: &str| {
            let id = store.create_task(|id| created(&format!("nook/{id}")));
            let id = id.unwrap().id;
            let sql =
                "INSERT INTO events (task_id, kind, data, recorded_at) VALUES (?1, ?2, '{}', 0)";
            store
                .conn
                .execute(sql, rusqlite::params![id, kind])
                .unwrap();
            id
        };
        let ids = [unreadable("future_thing"), unreadable("state_changed")];

        for store in [store, fixture.open()] {
            for (id, seq) in ids.into_iter().zip([2, 4]) {
                let message = store.events(id).unwrap_err().to_string();
                let says = format!("event {seq} in ");
                assert!(message.starts_with(&says), "{message}");
                assert!(
                    message.contains(" is not valid; to start again"),
                    "{message}"
                );
            }
            // The state that is not known does not hold a slot, and says what is wrong.
            let snapshot = store.snapshot().unwrap();
            assert_eq!((snapshot.seq, snapshot.tasks.len()), (4, 2));
            assert_eq!(store.used_slots().unwrap(), 1);
            let [first, second] = ids.map(|id| store.task(id).unwrap());
            assert_eq!(first.state, TaskState::Preparing);
            assert_eq!(second.state, TaskState::Error);
            assert!(second.reason.starts_with("event 4 in "), "{second:?}");
        }
        let next = fixture.open().create_task(|_| created("nook/3")).unwrap();
        assert_eq!(next.id.get(), 3);
    }

    #[test]
    fn stores_that_are_opened_together_know_what_the_others_recorded() {
        let fixture = Fixture::new();
        let stores = Stores::new(fixture.nook.clone());
        let open = || stores.open(&fixture.project).unwrap();
        let (mut one, other) = (open(), open());
        assert_eq!(other.tasks().unwrap(), []);
        let id = one.create_task(|_| created("nook/1")).unwrap().id;
        let ready = change(TaskState::Preparing, TaskState::Running, "ready");
        let task = one.change_state(id, ready.clone()).unwrap();
        assert_eq!(other.tasks().unwrap(), [task]);
        // Also what the store of another process recorded.
        let exited = change(TaskState::Running, TaskState::Verifying, "exited");
        let task = fixture.open().change_state(id, exited).unwrap();
        assert_eq!(other.task(id).unwrap(), task);
        assert!(one.change_state(id, ready).is_err());

        // The project was removed, and another one has its name.
        drop((one, other));
        std::fs::remove_dir_all(fixture.nook.project_dir(&fixture.project)).unwrap();
        assert_eq!(open().tasks().unwrap(), []);
        assert_eq!(open().last_seq().unwrap(), 0);
        let task = open().create_task(|_| created("nook/new")).unwrap();
        assert_eq!(task.id.get(), 1);
        assert_eq!(open().tasks().unwrap(), [task]);
    }

    #[test]
    fn events_are_read_back_in_order() {
        let fixture = Fixture::new();
        let mut store = fixture.open();
        let id = store.create_task(|_| created("nook/1")).unwrap().id;
        let other = store.create_task(|_| created("nook/2")).unwrap().id;
        let commit = CommitRecorded {
            commit: "c0ffee".to_owned(),
            created: true,
        };
        let diff = DiffSummary {
            base_commit: "ba5e".to_owned(),
            files: vec![
                FileChange {
                    path: "src/lib.rs".to_owned(),
                    is_new: false,
                    added: Some(10),
                    deleted: Some(2),
                },
                FileChange {
                    path: "logo.png".to_owned(),
                    is_new: true,
                    added: None,
                    deleted: None,
                },
            ],
        };
        store.record_commit(id, commit.clone()).unwrap();
        store.record_diff_summary(id, diff.clone()).unwrap();
        store
            .record_check(id, check("test", CheckOutcome::Failed))
            .unwrap();
        store
            .record_check(other, check("lint", CheckOutcome::Passed))
            .unwrap();
        store
            .record_check(id, check("lint", CheckOutcome::TimedOut))
            .unwrap();

        let recorded = store.events(id).unwrap();
        let events: Vec<Event> = recorded
            .iter()
            .map(|recorded| recorded.event.clone())
            .collect();
        assert_eq!(
            events,
            [
                Event::TaskCreated(created("nook/1")),
                Event::CommitRecorded(commit),
                Event::DiffSummaryRecorded(diff),
                Event::CheckResult(check("test", CheckOutcome::Failed)),
                Event::CheckResult(check("lint", CheckOutcome::TimedOut)),
            ]
        );
        let seqs: Vec<u64> = recorded.iter().map(|recorded| recorded.seq).collect();
        assert_eq!(seqs, [1, 3, 4, 5, 7]);
    }

    #[test]
    fn events_of_one_task_are_read_through_the_index() {
        let fixture = Fixture::new();
        let store = fixture.open();
        let plan: String = store
            .conn
            .query_row(
                &format!("EXPLAIN QUERY PLAN {EVENTS_OF_TASK}"),
                [1],
                |row| row.get(3),
            )
            .unwrap();
        assert!(plan.contains("events_by_task"), "{plan}");
    }

    #[test]
    fn events_are_stored_with_stable_kinds_and_fields() {
        let fixture = Fixture::new();
        let mut store = fixture.open();
        let id = store.create_task(|_| created("nook/1")).unwrap().id;
        store
            .record_check(id, check("test", CheckOutcome::TimedOut))
            .unwrap();
        let prepared = WorktreePrepared {
            copied: vec![CopiedFile {
                path: ".env".into(),
                sha256: "5ec2e7".to_owned(),
            }],
            shared: vec![SharedLink {
                path: "target".into(),
                target: "/repo/target".into(),
            }],
            made: None,
        };
        store.record_prepared(id, prepared).unwrap();
        let changed = RefsChanged {
            changes: vec![RefChange {
                name: "refs/heads/main".to_owned(),
                old: Some("ba5e".to_owned()),
                new: None,
            }],
            pulled: Vec::new(),
            heard: HeardOfRefs::NoChange,
        };
        store.record_refs_changed(id, changed).unwrap();
        let prompted = AgentPrompted {
            agent: "claude".to_owned(),
            prompt: "/skill fix it".to_owned(),
        };
        store.record_agent_prompt(id, prompted).unwrap();
        store
            .record_check_started(id, started("test", 1, 2))
            .unwrap();
        let rows: Vec<(String, String)> = store
            .conn
            .prepare("SELECT kind, data FROM events ORDER BY seq")
            .unwrap()
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        let data =
            |index: usize| -> serde_json::Value { serde_json::from_str(&rows[index].1).unwrap() };
        assert_eq!(rows[0].0, "task_created");
        assert_eq!(
            data(0),
            serde_json::json!({
                "branch": "nook/1",
                "worktree": "/n/worktrees/app/nook-1",
                "state": "preparing",
                "reason": "started",
            })
        );
        assert_eq!(rows[1].0, "check_result");
        assert_eq!(
            data(1),
            serde_json::json!({
                "name": "test",
                "on_fail": "fail",
                "outcome": "timed_out",
                "exit_code": null,
                "duration_ms": 1234,
                "commit": "c0ffee",
                "config_commit": "ba5e",
                "env_hash": "e1",
            })
        );
        assert_eq!(rows[2].0, "worktree_prepared");
        assert_eq!(
            data(2),
            serde_json::json!({
                "copied": [{ "path": ".env", "sha256": "5ec2e7" }],
                "shared": [{ "path": "target", "target": "/repo/target" }],
            })
        );
        assert_eq!(rows[3].0, "refs_changed");
        assert_eq!(
            data(3),
            serde_json::json!({
                "changes": [{ "name": "refs/heads/main", "old": "ba5e", "new": null }],
                "pulled": [],
                "heard": "no_change",
            })
        );
        assert_eq!(rows[4].0, "agent_prompted");
        assert_eq!(
            data(4),
            serde_json::json!({ "agent": "claude", "prompt": "/skill fix it" })
        );
        assert_eq!(rows[5].0, "check_started");
        assert_eq!(
            data(5),
            serde_json::json!({ "name": "test", "number": 1, "total": 2 })
        );
    }

    #[test]
    fn events_cannot_be_updated_or_deleted() {
        let fixture = Fixture::new();
        let mut store = fixture.open();
        store.create_task(|_| created("nook/1")).unwrap();
        for sql in ["UPDATE events SET data = '{}'", "DELETE FROM events"] {
            let error = store.conn.execute(sql, []).unwrap_err();
            assert!(error.to_string().contains("append-only"), "{sql}: {error}");
        }
        assert_eq!(store.events(TaskId::new(1).unwrap()).unwrap().len(), 1);
    }

    #[test]
    fn tasks_are_the_same_for_a_store_that_reads_every_event_again() {
        let fixture = Fixture::new();
        let mut store = fixture.open();
        let first = store.create_task(|_| created("nook/1")).unwrap().id;
        let second = store.create_task(|_| created("nook/2")).unwrap().id;
        let third = store
            .create_task(|_| TaskCreated {
                prompt: Some("a prompt".to_owned()),
                ..created("nook/3")
            })
            .unwrap()
            .id;
        store
            .change_state(
                first,
                change(TaskState::Preparing, TaskState::Running, "ready"),
            )
            .unwrap();
        store
            .change_state(
                first,
                change(TaskState::Running, TaskState::Verifying, "agent exited"),
            )
            .unwrap();
        store
            .record_check_started(first, started("test", 1, 1))
            .unwrap();
        store
            .record_check(first, check("test", CheckOutcome::Passed))
            .unwrap();
        for (from, to) in [
            (TaskState::Preparing, TaskState::Running),
            (TaskState::Running, TaskState::Verifying),
        ] {
            store
                .change_state(third, change(from, to, "moved"))
                .unwrap();
        }
        store
            .record_check_started(third, started("lint", 2, 3))
            .unwrap();
        store
            .change_state(
                first,
                change(TaskState::Verifying, TaskState::Passed, "all checks passed"),
            )
            .unwrap();
        store
            .change_state(
                second,
                change(TaskState::Preparing, TaskState::Error, "setup failed"),
            )
            .unwrap();
        let before = store.tasks().unwrap();
        assert_eq!(before[0].running_check, None, "the result ended the check");
        assert_eq!(before[2].running_check, Some(started("lint", 2, 3)));
        assert_eq!(before[2].prompt.as_deref(), Some("a prompt"));

        assert_eq!(fixture.open().tasks().unwrap(), before);
    }

    #[test]
    fn a_task_whose_issue_is_blocked_waits_from_the_start_and_knows_why() {
        let fixture = Fixture::new();
        let mut store = fixture.open();
        let blocked_by = sample_blockers();
        let made = store.request_blocked_task(
            ONE_SLOT,
            false,
            &[],
            &blocked_by[1..],
            &[],
            |id, trigger, _| {
                let worktree = PathBuf::from(format!("/w/{id}"));
                TaskCreated::new(trigger, format!("nook/{id}"), worktree, "new".to_owned())
            },
        );
        let made = made.unwrap();
        assert_eq!(
            (made.state, &made.blocked_by[..]),
            (TaskState::Waiting, &blocked_by[1..])
        );
    }

    #[test]
    fn what_holds_tasks_back_is_the_same_for_a_store_that_reads_every_event_again() {
        use TaskState::{Dropped, Error, Preparing};
        let fixture = Fixture::new();
        let mut store = fixture.open();
        let first = store.create_task(|_| created("nook/1")).unwrap().id;
        let new = |id: TaskId, trigger, _| {
            let worktree = PathBuf::from(format!("/w/{id}"));
            TaskCreated::new(trigger, format!("nook/{id}"), worktree, "new".to_owned())
        };
        let mut request = |after: &[TaskId]| {
            let task = store.request_task(ONE_SLOT, false, after, &[], new);
            task.unwrap().id
        };
        let waits = request(&[first]);
        let (queued, urgent) = (request(&[]), request(&[]));
        let is_urgent = Reschedule {
            priority: Some(Priority::Urgent),
            ..Reschedule::default()
        };
        store.reschedule(urgent, &is_urgent).unwrap();
        // The store has read one event at a time, and the other one reads them all at once.
        let same = |store: &EventStore| {
            let tasks = store.tasks().unwrap();
            assert_eq!(fixture.open().tasks().unwrap(), tasks);
            tasks
        };

        let tasks = same(&store);
        let place = |id: TaskId| {
            let task = tasks.iter().find(|task| task.id == id).unwrap();
            task.turn.as_ref().unwrap().place
        };
        let places = [urgent, waits, queued].map(place);
        assert_eq!(places, [Some(1), Some(2), Some(3)]);

        let fails = change(Preparing, Error, "it failed");
        store.change_state(first, fails).unwrap();
        let held = |state| [Holder { task: first, state }];
        assert_eq!(same(&store)[1].held_back_by, held(Error));

        let dropped = change(Error, Dropped, "the user dropped it");
        store.change_state(first, dropped).unwrap();
        let tasks = same(&store);
        assert_eq!(tasks[1].held_back_by, held(Dropped));
        let turn = tasks[1].turn.as_ref().unwrap();
        assert_eq!(
            (turn.place, &turn.stuck_behind[..]),
            (None, &held(Dropped)[..])
        );
    }

    #[test]
    fn a_task_knows_the_state_before_its_current_one() {
        let fixture = Fixture::new();
        let mut store = fixture.open();
        let id = store.create_task(|_| created("nook/1")).unwrap().id;
        assert_eq!(store.task(id).unwrap().previous_state, None);

        for (from, to) in [
            (TaskState::Preparing, TaskState::Running),
            (TaskState::Running, TaskState::Verifying),
            (TaskState::Verifying, TaskState::Error),
        ] {
            let task = store.change_state(id, change(from, to, "moved")).unwrap();
            assert_eq!(task.previous_state, Some(from));
        }
        store
            .record_check(id, check("test", CheckOutcome::Passed))
            .unwrap();
        assert_eq!(
            store.task(id).unwrap().previous_state,
            Some(TaskState::Verifying),
            "an event that is not a change of state leaves it"
        );
    }

    #[test]
    fn events_after_gives_the_next_events_oldest_first_up_to_the_limit() {
        let fixture = Fixture::new();
        let mut store = fixture.open();
        let first = store.create_task(|_| created("nook/1")).unwrap().id;
        let second = store.create_task(|_| created("nook/2")).unwrap().id;
        for id in [first, second, first, second] {
            store
                .record_check(id, check("test", CheckOutcome::Passed))
                .unwrap();
        }
        let seqs = |events: Vec<crate::event::RecordedEvent>| -> Vec<u64> {
            events.iter().map(|recorded| recorded.seq).collect()
        };

        assert_eq!(store.last_seq().unwrap(), 6);
        assert_eq!(
            seqs(store.events_after(0, 100).unwrap()),
            [1, 2, 3, 4, 5, 6]
        );
        assert_eq!(seqs(store.events_after(0, 2).unwrap()), [1, 2]);
        assert_eq!(seqs(store.events_after(2, 3).unwrap()), [3, 4, 5]);
        assert_eq!(seqs(store.events_after(5, 100).unwrap()), [6]);
        assert_eq!(store.events_after(6, 100).unwrap(), vec![]);
        let all = store.events_after(0, 100).unwrap();
        let by_task: Vec<_> = [first, second]
            .into_iter()
            .flat_map(|id| store.events(id).unwrap())
            .collect();
        assert_eq!(all.len(), by_task.len());
        for recorded in by_task {
            assert!(all.contains(&recorded), "{recorded:?}");
        }
    }

    #[test]
    fn a_snapshot_has_the_last_event_and_the_tasks_as_of_it() {
        let fixture = Fixture::new();
        let mut store = fixture.open();
        let empty = store.snapshot().unwrap();
        assert_eq!((empty.seq, empty.tasks), (0, vec![]));

        let id = store.create_task(|_| created("nook/1")).unwrap().id;
        store
            .change_state(
                id,
                change(TaskState::Preparing, TaskState::Running, "ready"),
            )
            .unwrap();
        store.create_task(|_| created("nook/2")).unwrap();

        let snapshot = store.snapshot().unwrap();

        assert_eq!(snapshot.seq, 3);
        let states: Vec<_> = { snapshot.tasks.iter() }
            .map(|overview| (overview.id.get(), overview.state))
            .collect();
        assert_eq!(states, [(1, TaskState::Running), (2, TaskState::Preparing)]);
        assert_eq!(store.used_slots().unwrap(), 2);
    }

    #[test]
    fn every_committed_event_signals_and_a_failed_change_does_not() {
        let fixture = Fixture::new();
        let stores = Stores::new(fixture.nook.clone());
        let mut recorded = stores.subscribe();
        let mut store = stores.open(&fixture.project).unwrap();
        assert!(!recorded.has_changed().unwrap(), "opening records nothing");
        let signalled = |recorded: &mut watch::Receiver<()>| {
            let changed = recorded.has_changed().unwrap();
            recorded.borrow_and_update();
            changed
        };

        let id = store.create_task(|_| created("nook/1")).unwrap().id;
        assert!(signalled(&mut recorded), "a created task");
        store
            .change_state(
                id,
                change(TaskState::Preparing, TaskState::Running, "ready"),
            )
            .unwrap();
        assert!(signalled(&mut recorded), "a changed state");
        store
            .record_check(id, check("test", CheckOutcome::Passed))
            .unwrap();
        assert!(signalled(&mut recorded), "a recorded event");
        store
            .change_state(
                id,
                change(TaskState::Preparing, TaskState::Error, "outdated"),
            )
            .unwrap_err();
        assert!(!signalled(&mut recorded), "a refused change");
        assert_eq!(store.start_next(ONE_SLOT).unwrap(), None);
        assert!(!signalled(&mut recorded), "no task to start");
    }

    #[test]
    fn open_creates_a_private_database() {
        let fixture = Fixture::new();
        drop(fixture.open());

        let path = fixture.nook.database(&fixture.project);
        let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&path), 0o600);
        assert_eq!(mode(&fixture.nook.project_dir(&fixture.project)), 0o700);

        let mut store = fixture.open();
        store.create_task(|_| created("nook/1")).unwrap();
        drop(store);
        assert_eq!(fixture.open().tasks().unwrap().len(), 1);
    }

    /// The error of opening a database that `content` made, which stays as it was.
    fn refused(content: &str) -> String {
        let fixture = Fixture::new();
        let path = fixture.nook.database(&fixture.project);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let other = rusqlite::Connection::open(&path).unwrap();
        other.execute_batch(content).unwrap();
        let holds = || -> (u32, String) {
            let sql = "SELECT (SELECT user_version FROM pragma_user_version), \
                       (SELECT group_concat(sql) FROM sqlite_schema)";
            let holds = other.query_row(sql, [], |row| Ok((row.get(0)?, row.get(1)?)));
            holds.unwrap()
        };
        let before = holds();

        let error = EventStore::open(&fixture.nook, &fixture.project).unwrap_err();

        assert_eq!(holds(), before);
        let dir = path.parent().unwrap().to_str().unwrap();
        error.to_string().replace(dir, "DIR")
    }

    const START_AGAIN: &str = "; to start again without its tasks, run `nook daemon stop` and \
                               move DIR away, which leaves every branch";

    #[test]
    fn a_database_from_another_version_of_nook_is_refused() {
        // The last one with a table of tasks, and the first one.
        for version in [OLDEST - 1, 1] {
            let old = format!(
                "{SCHEMA} CREATE TABLE tasks (id INTEGER PRIMARY KEY, state TEXT) STRICT; \
                 PRAGMA user_version = {version};"
            );
            let says = "the database DIR/nook.db was made by an older nook, whose tasks this one \
                        cannot read";
            assert_eq!(refused(&old), format!("{says}{START_AGAIN}"));
        }
        let (newer, supported) = (VERSION + 1, VERSION);
        let new = format!("{SCHEMA} PRAGMA user_version = {newer};");
        let says = format!(
            "the database DIR/nook.db has schema version {newer}, but this nook supports up to \
             {supported}; upgrade nook"
        );
        assert_eq!(refused(&new), says);
    }

    #[test]
    fn a_database_of_the_oldest_version_that_is_read_keeps_its_tasks_and_gets_the_current_one() {
        let fixture = Fixture::new();
        let mut store = fixture.open();
        let id = store.create_task(|_| created("nook/1")).unwrap().id;
        store
            .conn
            .pragma_update(None, "user_version", OLDEST)
            .unwrap();
        // It is from before there were issues in it.
        store
            .conn
            .execute_batch("DROP TABLE issues; DROP TABLE agreed_issues; DROP TABLE issue_sync;")
            .unwrap();
        drop(store);

        let mut store = fixture.open();

        let old = store.task(id).unwrap();
        assert_eq!(old.branch, "nook/1");
        assert_eq!(store.issues().unwrap(), []);
        assert!(store.agreed_issues().unwrap().is_empty());
        assert_eq!(store.issue_sync().unwrap(), None);

        // A new task can need one that is from before tasks waited for others.
        let new = |id: TaskId, trigger, _| {
            let worktree = PathBuf::from(format!("/w/{id}"));
            TaskCreated::new(trigger, format!("nook/{id}"), worktree, "new".to_owned())
        };
        let waits = store.request_task(ONE_SLOT, false, &[id], &[], new);
        let waits = waits.unwrap();
        assert_eq!(waits.state, TaskState::Waiting);
        let held = Holder {
            task: id,
            state: old.state,
        };
        assert_eq!(waits.held_back_by, [held]);
        assert_eq!(store.task(waits.id).unwrap(), waits);
        let passes = change(old.state, TaskState::Passed, "it passed");
        store.change_state(id, passes).unwrap();
        let next = store.start_next(ONE_SLOT).unwrap();
        assert_eq!(next.map(|task| task.id), Some(waits.id));
        let version: u32 = store
            .conn
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .unwrap();
        assert_eq!(version, VERSION);
    }

    #[test]
    fn a_queued_task_waits_again_while_one_that_it_needs_runs_again() {
        use TaskState::{Passed, Preparing, Queued, Running, Waiting};
        let fixture = Fixture::new();
        let mut store = fixture.open();
        let first = store.create_task(|_| created("nook/1")).unwrap().id;
        let passes = change(Preparing, Passed, "it passed");
        store.change_state(first, passes).unwrap();
        // It has the only slot.
        store.create_task(|_| created("nook/2")).unwrap();
        let new = |id: TaskId, trigger, _| {
            let worktree = PathBuf::from(format!("/w/{id}"));
            TaskCreated::new(trigger, format!("nook/{id}"), worktree, "new".to_owned())
        };
        let task = store.request_task(ONE_SLOT, false, &[first], &[], new);
        let task = task.unwrap();
        assert_eq!(task.state, Queued);

        let talks = change(Passed, Running, "the user started a conversation");
        store.change_state(first, talks).unwrap();

        let waits = store.task(task.id).unwrap();
        assert_eq!(waits.state, Waiting);
        let held = Holder {
            task: first,
            state: Running,
        };
        assert_eq!(waits.held_back_by, [held]);

        let passes = change(Running, Passed, "nothing changed");
        store.change_state(first, passes).unwrap();
        assert_eq!(store.task(task.id).unwrap().state, Queued);
    }

    #[test]
    fn the_tasks_after_an_event_leave_out_what_came_later() {
        let fixture = Fixture::new();
        let mut store = fixture.open();
        let first = store.create_task(|_| created("nook/1")).unwrap();
        let seq = store.last_seq().unwrap();
        let reason = "agent started";
        let change = change(TaskState::Preparing, TaskState::Running, reason);
        store.change_state(first.id, change).unwrap();
        store.create_task(|_| created("nook/2")).unwrap();

        let tasks = store.tasks_after(seq).unwrap();

        assert_eq!(tasks.into_values().collect::<Vec<_>>(), [first]);
    }

    #[test]
    fn a_database_of_another_program_is_refused() {
        let says = "the database DIR/nook.db was not made by nook";
        let songs = "CREATE TABLE songs (name)";
        assert_eq!(refused(songs), format!("{says}{START_AGAIN}"));
    }
}
