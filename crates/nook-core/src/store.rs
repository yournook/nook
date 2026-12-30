//! The event store of a project, `~/.nook/projects/<project>/nook.db`.
//!
//! Everything that happens to a task is appended to the `events` table, which is never
//! updated or deleted from; triggers reject both. What the tasks are now comes out when the
//! events are taken in one after the other, which [`crate::task::fold`] does. The stores
//! that are opened from the same [`Stores`] keep the result together, so that each event is
//! read once. The database holds nothing else but a copy of [the issues](issues) on GitHub,
//! whether the project is [stopped](stop) and [was before](project_history), [the refs](refs_read)
//! that each run that is still on read before it, and [what Nook wrote](issue_reports) to the
//! issues of the tasks.
//!
//! The version of the schema and of what the events mean is in `PRAGMA user_version`. A
//! store refuses a database with another one.
//!
//! What a feature records is next to the data of its events, in the `event.rs` of the
//! feature.

mod change_all;
mod connection;
mod create_all;
mod first_end;
#[cfg(test)]
pub(crate) mod fixture;
mod issue_reports;
mod issues;
pub(crate) mod lead_acts;
mod project_history;
mod readable;
mod refs_read;
mod retry_stop;
mod stop;
mod take_in_task;
mod timeline;

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs::{DirBuilder, OpenOptions};
use std::io;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use rusqlite::{
    Connection, ErrorCode, OpenFlags, Params, Transaction, TransactionBehavior, params,
};
use serde_json::Value;
use tokio::sync::watch;

use self::connection::{SharedConnection, alone};
pub use self::readable::ensure_readable;
use crate::Error;
use crate::dependency::{self, Blocker};
use crate::error::describe;
use crate::event::{
    BlockersChanged, Event, RecordedEvent, StateChanged, TaskCreated, from_millis, to_millis,
};
use crate::hold::{self, Hold, Limits};
use crate::next_start::StartReason;
use crate::paths::NookDir;
use crate::pattern::PathPattern;
use crate::project::ProjectName;
use crate::project_history::RetryStops;
use crate::protocol::Snapshot;
use crate::pull_request::PullRequestStatus;
use crate::queue::{self, PrioritySource, Reschedule};
use crate::recovery::kept::Kept;
use crate::retry_stop::Streak;
use crate::stop::{Stop, lets_start};
use crate::task::fold::{fold, fold_unarranged};
use crate::task::{Task, TaskId, TaskState};
use crate::transition::Trigger;

/// How long to wait for another connection to release the database.
const BUSY_TIMEOUT: Duration = Duration::from_secs(5);

/// How long to wait before the switch to WAL mode is tried again after another
/// connection held it up.
const WAL_RETRY: Duration = Duration::from_millis(5);

/// The tables of the events, of the issues, of what was written to them, of the stop, and of
/// the refs that runs read.
const SCHEMA: &str = concat!(
    include_str!("store/issue_reports.sql"),
    include_str!("store/schema.sql"),
    include_str!("store/issues.sql"),
    include_str!("store/stop.sql"),
    include_str!("store/refs_read.sql")
);

/// The version of [`SCHEMA`] and of the events, and the only one that this nook reads.
///
/// Only a release raises it, once for everything that changed since the last one, see
/// `docs/releases.md`.
const VERSION: u32 = 59;

const EVENTS_OF_TASK: &str = "SELECT seq, task_id, kind, data, recorded_at FROM events \
                              WHERE task_id = ?1 ORDER BY seq";
const EVENTS_OF_KIND: &str = "SELECT seq, task_id, kind, data, recorded_at FROM events \
                              WHERE kind = ?1 ORDER BY seq";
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

    /// Opens the database of `project` and never makes one. If it has none yet, the store is
    /// empty and refuses to record anything. Only what [`create`](Self::create) opens can record
    /// something about a project that has no task.
    ///
    /// # Errors
    ///
    /// Returns [`Error::EventStore`] if nobody can tell whether there is a database, for example
    /// because the project is a link to a disk that is away, and if SQLite fails. Also fails if
    /// another version of nook or another program made the database.
    pub fn open(&self, project: &ProjectName) -> Result<EventStore, Error> {
        if self.nook.has_database(project)? {
            return self.open_file(project);
        }
        let store = self.empty(project)?;
        let read_only = store.conn.pragma_update(None, "query_only", true);
        read_only.in_db(&store.path)?;
        Ok(store)
    }

    /// Like [`open`](Self::open), for an [attempt](EventStore::attempt) that is not recorded. If
    /// there is no database, everything that is written goes with the store.
    pub(crate) fn open_to_check(&self, project: &ProjectName) -> Result<EventStore, Error> {
        if self.nook.has_database(project)? {
            self.open_file(project)
        } else {
            self.empty(project)
        }
    }

    /// A store in memory, for a project without a database.
    fn empty(&self, project: &ProjectName) -> Result<EventStore, Error> {
        let path = self.nook.database(project);
        let conn = Connection::open_in_memory().in_db(&path)?;
        let mut store = EventStore {
            conn: SharedConnection::open(&path, || Ok::<_, Error>(conn))?,
            path,
            recorded: self.recorded.clone(),
            // What is known of the tasks is about the database.
            folded: Arc::default(),
        };
        store.create_schema()?;
        Ok(store)
    }

    /// Opens the database of `project`, and makes it and its directory if it is certain that
    /// there is none. It is for the first task of a project, and for what a project can have
    /// before that: a stop, and the issues on GitHub.
    ///
    /// A directory or file that this creates is readable by its owner only; the mode of an
    /// existing one is left as it is.
    ///
    /// # Errors
    ///
    /// Fails as [`open`](Self::open) does, and if the directory or file cannot be created.
    pub fn create(&self, project: &ProjectName) -> Result<EventStore, Error> {
        if !self.nook.has_database(project)? {
            self.create_file(project)?;
        }
        self.open_file(project)
    }

    fn create_file(&self, project: &ProjectName) -> Result<(), Error> {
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
        // another process could then corrupt the database. The new one is closed before
        // another thread can open it.
        let created = alone(&path, || {
            let mut options = OpenOptions::new();
            options.create_new(true).write(true).mode(0o600);
            options.open(&path).map(drop)
        });
        match created {
            // Another connection may have created it meanwhile.
            Err(source) if source.kind() != io::ErrorKind::AlreadyExists => {
                Err(Error::EventStore {
                    what: format!("could not create {}", path.display()),
                    source: source.into(),
                })
            }
            _ => Ok(()),
        }
    }

    /// Opens the database that is there.
    fn open_file(&self, project: &ProjectName) -> Result<EventStore, Error> {
        let path = self.nook.database(project);
        // Its disk can go away right now. Otherwise SQLite would make another one in its place.
        let flags = OpenFlags::default() - OpenFlags::SQLITE_OPEN_CREATE;
        let conn = SharedConnection::open(&path, || {
            let conn = Connection::open_with_flags(&path, flags).in_db(&path)?;
            configure(&conn, &path)?;
            Ok::<_, Error>(conn)
        })?;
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
        store.create_schema()?;
        Ok(store)
    }
}

/// The event store of one project.
#[derive(Debug)]
pub struct EventStore {
    conn: SharedConnection,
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
    /// Its automatic retries that failed in a row.
    streak: Streak,
    /// When those were stopped and allowed again.
    retry_stops: RetryStops,
    /// Who stopped these tasks since this daemon runs, also if the database could not
    /// [keep](EventStore::keep_stop) that, until their runs have ended. Nothing
    /// else of what is kept is in here.
    stopped: BTreeMap<TaskId, Kept>,
    /// The tasks whose current runs [failed](EventStore::note_failed) before somebody stopped them,
    /// until that is recorded.
    failed: BTreeSet<TaskId>,
    /// How the last step of these tasks ended, if the database could not
    /// [keep](EventStore::keep_end) that, until it is recorded.
    ended: BTreeMap<TaskId, StateChanged>,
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
    /// `events`, or if its automatic retries are and one of them begins one.
    fn ensure_may_start(&self, events: &[Event]) -> Result<(), Error> {
        match &self.stop {
            Some(stop) if events.iter().any(lets_start) => {
                return Err(Error::ProjectStopped { stop: stop.clone() });
            }
            _ => {}
        }
        let begins_retry =
            |event: &Event| matches!(event, Event::StateChanged(change) if change.auto_retry);
        match self.streak.stop() {
            Some(stop) if events.iter().any(begins_retry) => Err(Error::RetriesStopped { stop }),
            _ => Ok(()),
        }
    }

    /// Whether `task` waits in the queue for an automatic retry that does not start, because those
    /// of the project are stopped.
    pub(crate) fn is_held_retry(&self, task: &Task) -> bool {
        self.streak.stop().is_some() && task.queued_by() == Some(StartReason::AutoRetry)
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
            Ok(recorded) => {
                let before = self.tasks.get(&recorded.task);
                let stop = self.streak.stop();
                self.streak.take(before, &recorded);
                let at = recorded.recorded_at;
                self.retry_stops.take(stop, self.streak.stop(), at);
                fold_unarranged(&mut self.tasks, &recorded)
            }
            Err(error) => {
                tracing::error!(task = %stored.task, error = describe(&error), "left out an event");
                let task = self.tasks.get_mut(&stored.task);
                task.is_some_and(|task| task.miss(&stored.kind, error.to_string()))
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
            .filter(|task| !task.held_by_rule(&limits.no_rule))
            .filter(|task| !self.is_held_retry(task))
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

    /// Opens the database of `project` on its own and makes it if there is none, as
    /// [`Stores::create`] does.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Stores::create`].
    pub fn create(nook: &NookDir, project: &ProjectName) -> Result<Self, Error> {
        Stores::new(nook.clone()).create(project)
    }

    /// Creates the schema in a database that is empty.
    fn create_schema(&mut self) -> Result<(), Error> {
        let path = &self.path;
        // Looks first, so that a database that has it is opened without waiting for the
        // write lock.
        if has_schema(&self.conn, path)? {
            return Ok(());
        }
        let tx = begin(&mut self.conn).in_db(path)?;
        // Another connection may have created it meanwhile.
        if has_schema(&tx, path)? {
            return Ok(());
        }
        tx.execute_batch(SCHEMA).in_db(path)?;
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
    /// project refuses it. The end of a run is recorded here too, so this is where a stop by the
    /// user counts that came at any moment before that.
    fn append(
        &mut self,
        decide: impl FnOnce(&Folded) -> Result<Option<(TaskId, Vec<Event>)>, Error>,
    ) -> Result<Option<Task>, Error> {
        let path = &self.path;
        let tx = begin(&mut self.conn).in_db(path)?;
        let (id, events, mut task) = {
            let mut folded = lock(&self.folded);
            folded.catch_up(&tx, path)?;
            let Some((id, mut events)) = decide(&folded)? else {
                return Ok(None);
            };
            folded.ensure_may_start(&events)?;
            lead_acts::ensure_may_act(&tx, path, id, &events)?;
            refs_read::heed_stop(&tx, path, &folded, id, &mut events)?;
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
        let is_over = task.as_ref().is_some_and(|task| !task.state.is_active());
        if is_over {
            refs_read::forget(&tx, path, id)?;
        }
        tx.commit().in_db(path)?;
        if is_over {
            let mut folded = lock(&self.folded);
            folded.stopped.remove(&id);
            folded.failed.remove(&id);
            folded.ended.remove(&id);
        }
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
        self.add_task(|_, id| Ok(init(id)))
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
        self.add_task(|tasks, id| {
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

    fn add_task(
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
    /// from an outdated view of the task is rejected. Only a task that is given up before it
    /// starts can have moved between Waiting and Queued meanwhile. The change is then recorded
    /// from the state in which it is now.
    ///
    /// # Errors
    ///
    /// Returns [`Error::TaskNotFound`] if there is no such task,
    /// [`Error::ProjectStopped`] if an agent or a gate would start in a stopped project, and
    /// [`Error::EventStore`] if SQLite fails. Also fails if the task is not in
    /// `change.from`, or if a closed task would become active while another active task
    /// uses its branch or worktree.
    pub fn change_state(&mut self, id: TaskId, change: StateChanged) -> Result<Task, Error> {
        self.change_state_after(id, Vec::new(), change)
    }

    /// Moves a task like [`EventStore::change_state`], and records the `events` before the change in
    /// the same transaction.
    pub(crate) fn change_state_after(
        &mut self,
        id: TaskId,
        events: Vec<Event>,
        change: StateChanged,
    ) -> Result<Task, Error> {
        self.change_state_within(id, events, |_| Ok(change))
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

    /// Closes a task like [`EventStore::change_state`], and records in the same transaction what
    /// GitHub said about the merge, if that is new.
    ///
    /// # Errors
    ///
    /// Fails as [`EventStore::change_state`] does.
    pub(crate) fn record_merged(
        &mut self,
        id: TaskId,
        status: Option<PullRequestStatus>,
        change: StateChanged,
    ) -> Result<Task, Error> {
        let observed = status.map(|status| Event::PullRequestObserved(Box::new(status)));
        self.change_state_after(id, observed.into_iter().collect(), change)
    }

    /// Moves a task that has ended like [`EventStore::change_state`], and decides
    /// in the same transaction whether it may start, as
    /// [`EventStore::request_task`] does. `talks` is whether the new run is a
    /// conversation, and `init` is given what keeps it from starting, if anything does. The `events`
    /// come before the change.
    ///
    /// # Errors
    ///
    /// Returns the error of `init` and the errors of
    /// [`EventStore::change_state`].
    pub fn request_retry(
        &mut self,
        id: TaskId,
        events: Vec<Event>,
        limits: &Limits,
        talks: bool,
        init: impl FnOnce(Option<Hold>) -> Result<StateChanged, Error>,
    ) -> Result<Task, Error> {
        self.change_state_within(id, events, |tasks| {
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
            let mut change = init(tasks)?;
            // Which of the two it is comes from other tasks, and they end also while the worktree
            // of this one is removed. Whoever gives it up means both.
            if task.state.is_pending() && change.from.is_pending() && change.to.is_closed() {
                change.from = task.state;
            }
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

    /// Records the event that `decide` makes for the task `id` as it is at that moment, or fails
    /// as `decide` does. Returns the task as it is right after that.
    pub(crate) fn record_checked(
        &mut self,
        id: TaskId,
        decide: impl FnOnce(&Task) -> Result<Option<Event>, Error>,
    ) -> Result<Task, Error> {
        let changed = self.append(|tasks| {
            let event = decide(tasks.task(id)?)?;
            Ok(event.map(|event| (id, vec![event])))
        })?;
        changed.map_or_else(|| self.task(id), Ok)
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

    /// What the machine lacks, if that is what holds back the queued tasks that are no
    /// conversations.
    ///
    /// # Errors
    ///
    /// Returns [`Error::EventStore`] if SQLite fails.
    pub(crate) fn no_room(&self, limits: &Limits) -> Result<Option<Hold>, Error> {
        let folded = self.folded()?;
        let needs_none = |task: &Task| {
            task.talks || task.held_by_rule(&limits.no_rule) || folded.is_held_retry(task)
        };
        if folded.stop.is_some() || folded.queued().all(needs_none) {
            return Ok(None);
        }
        let hold = hold::by_limits(limits, &folded.tasks, None);
        Ok(hold.filter(Hold::is_no_room))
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

    /// Every event of the project with this `kind`, oldest first.
    ///
    /// # Errors
    ///
    /// Returns [`Error::EventStore`] if SQLite fails. Also fails if a stored event
    /// cannot be read.
    pub(crate) fn events_of_kind(&self, kind: &str) -> Result<Vec<RecordedEvent>, Error> {
        read_events(&self.conn, &self.path, EVENTS_OF_KIND, [kind])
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

    /// Refuses a run of the ended task `id` that takes a slot at once if something holds it back
    /// now, for the reason that [`EventStore::change_state_in_slot`] would name.
    ///
    /// # Errors
    ///
    /// Returns [`Error::ProjectStopped`], [`Error::HeldBack`], or an error of
    /// [`EventStore::hold`].
    pub(crate) fn ensure_free(&self, limits: &Limits, id: TaskId) -> Result<(), Error> {
        let folded = self.folded()?;
        if let Some(stop) = &folded.stop {
            return Err(Error::ProjectStopped { stop: stop.clone() });
        }
        match folded.hold(limits, Some(id), &folded.task(id)?.scope) {
            Some(hold) => Err(Error::HeldBack { hold }),
            None => Ok(()),
        }
    }

    /// What keeps the queued task `id` from starting besides the tasks that it needs and its
    /// [closed pull request](Task::held_by_rule), if anything does.
    ///
    /// # Errors
    ///
    /// Returns [`Error::TaskNotFound`] if there is no such task and
    /// [`Error::EventStore`] if SQLite fails.
    pub(crate) fn hold(&self, limits: &Limits, id: TaskId) -> Result<Option<Hold>, Error> {
        let folded = self.folded()?;
        let task = folded.task(id)?;
        if folded.is_held_retry(task) {
            // It stays also once the project is started and a slot is free.
            return Ok(Some(Hold::Retries));
        }
        let hold = folded.hold(limits, Some(id), &task.scope);
        // A stop is all that holds back a conversation.
        Ok(hold.filter(|hold| !task.talks || *hold == Hold::Stopped))
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Whether the database has the schema, or is empty.
///
/// # Errors
///
/// Fails if another version of nook, or another program, made the database.
fn has_schema(conn: &Connection, path: &Path) -> Result<bool, Error> {
    let (version, content): (u32, u32) = conn
        .query_row(
            "SELECT user_version, (SELECT count(*) FROM sqlite_schema) FROM pragma_user_version",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .in_db(path)?;
    let database = path.display();
    match version {
        VERSION => Ok(true),
        0 if content == 0 => Ok(false),
        0 => Err(Error::other(format!(
            "the database {database} was not made by nook{}",
            start_again(path)
        ))),
        1..VERSION => Err(Error::other(format!(
            "the database {database} was made by an older version of nook, and this one cannot \
             read or convert it{}",
            start_again(path)
        ))),
        _ => Err(Error::other(format!(
            "the database {database} has schema version {version}, but this nook supports up to \
             {VERSION}; upgrade nook"
        ))),
    }
}

/// Sets up the connection, which has its lock then. Fails before that changes the database if
/// this nook does not read it.
fn configure(conn: &Connection, path: &Path) -> Result<(), Error> {
    conn.busy_timeout(BUSY_TIMEOUT).in_db(path)?;
    has_schema(conn, path)?;
    // SQLite does not call the busy handler when another connection is
    // setting up the WAL, which it does whenever the last connection of a
    // database has closed and a new one opens. Opens at the same moment,
    // such as a subscription's and the scheduler's, would then fail.
    let deadline = Instant::now() + BUSY_TIMEOUT;
    let is_early = || deadline.checked_duration_since(Instant::now()).is_some();
    let mode: String = loop {
        let switched = conn.pragma_update_and_check(None, "journal_mode", "wal", |row| row.get(0));
        match switched {
            Err(rusqlite::Error::SqliteFailure(error, _))
                if error.code == ErrorCode::DatabaseBusy && is_early() =>
            {
                thread::sleep(WAL_RETRY);
            }
            other => break other.in_db(path)?,
        }
    };
    if mode != "wal" {
        tracing::warn!(
            database = %path.display(),
            mode,
            "could not switch the database to WAL mode"
        );
    }
    conn.pragma_update(None, "synchronous", "full")
        .in_db(path)?;
    // The switch to WAL of a new database ends without a lock, and only the next read takes it.
    has_schema(conn, path).map(drop)
}

/// Starts a transaction that no other connection writes during.
fn begin(conn: &mut Connection) -> rusqlite::Result<Transaction<'_>> {
    // The one in memory of a project without a database has no other connection, and refuses a
    // transaction that is to write, although most look first whether there is the task.
    let is_in_memory = conn.path().is_none_or(str::is_empty);
    conn.transaction_with_behavior(if is_in_memory {
        TransactionBehavior::Deferred
    } else {
        TransactionBehavior::Immediate
    })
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
        "; to start again without its tasks, run `nook daemon stop` and move away or delete the \
         directory {}; the branches and the pull requests of the tasks stay",
        dir.display()
    )
}

#[cfg(test)]
mod tests;
