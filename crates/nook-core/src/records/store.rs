//! Everything that happens to a task is appended to the `events` table, which is never updated or
//! deleted from; triggers reject both. What the tasks are now comes from
//! [`crate::records::task::fold`]. The stores that are opened from the same [`Stores`] keep the
//! result together, so that each event is read once. What else the database holds is no event: [the
//! issues](issues), whether the project is [stopped](stop), [the refs](refs_read) that each run
//! read before it, and [what Nook wrote](issue_reports) to the issues.
//!
//! The version of the schema and of what the events mean is in `PRAGMA user_version`. A store
//! [converts](convert) a database of an older release, and refuses any other version.

mod connection;
mod convert;
mod first_end;
#[cfg(test)]
pub(crate) mod fixture;
mod issue_reports;
mod issues;
pub(crate) mod kept;
mod readable;
mod refs_read;
mod stop;
mod timeline;

use crate::system::paths::has_database;
use std::collections::{BTreeMap, HashMap};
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
use self::convert::{STEPS, Step};
pub use self::readable::{Newer, ensure_readable, is_too_new, newer};
use crate::Error;
use crate::records::hold::{self, Hold, Limits};
use crate::records::pull_request::{ByNook, PullRequestStatus};
use crate::records::queue::{self, PrioritySource, Reschedule};
use crate::records::stop::{Stop, lets_start};
use crate::records::store::kept::Kept;
use crate::records::task::fold::{fold, fold_unarranged, miss};
use crate::records::task::{Seen, Task, TaskId, TaskState};
use crate::records::task_log;
use crate::records::transition::Trigger;
use crate::repository::project::ProjectName;
use crate::system::error::describe;
use crate::system::paths::NookDir;
use nook_protocol::dependency::{self, Blocker};
use nook_protocol::earlier::Links;
use nook_protocol::event::{
    BlockersChanged, Event, MergeStarted, ProcessGroupStarted, RecordedEvent, StateChanged,
    TaskCreated, from_millis, to_millis,
};
use nook_protocol::pattern::PathPattern;
use nook_protocol::protocol::{Snapshot, TeardownLeft};

/// How long to wait for another connection to release the database.
pub(crate) const BUSY_TIMEOUT: Duration = Duration::from_secs(5);

/// How long to wait before the switch to WAL mode is tried again after another
/// connection held it up.
const WAL_RETRY: Duration = Duration::from_millis(5);

const SCHEMA: &str = concat!(
    include_str!("store/issue_reports.sql"),
    include_str!("store/schema.sql"),
    include_str!("store/issues.sql"),
    include_str!("store/stop.sql"),
    include_str!("store/refs_read.sql")
);

/// The version of [`SCHEMA`] and of the events. Only a release raises it, once for everything that
/// changed, and adds a [step](STEPS), see `docs/releases.md`.
const VERSION: u32 = 60;

const EVENTS_OF_TASK: &str = "SELECT seq, task_id, kind, data, recorded_at FROM events \
                              WHERE task_id = ?1 ORDER BY seq";
const EVENTS_OF_KIND: &str = "SELECT seq, task_id, kind, data, recorded_at FROM events \
                              WHERE kind = ?1 ORDER BY seq";
const EVENTS_AFTER: &str = "SELECT seq, task_id, kind, data, recorded_at FROM events \
                            WHERE seq > ?1 ORDER BY seq LIMIT ?2";
const EVENTS_UP_TO: &str = "SELECT seq, task_id, kind, data, recorded_at FROM events \
                            WHERE seq <= ?1 ORDER BY seq";

/// The stores of one daemon know together what the tasks are, and those of one project signal the
/// same channel.
#[derive(Debug, Clone)]
pub struct Stores {
    nook: NookDir,
    /// For each project, signaled after every commit that appended an event.
    recorded: Arc<Mutex<HashMap<ProjectName, watch::Sender<()>>>>,
    tasks: Arc<Mutex<HashMap<ProjectName, Arc<Mutex<Folded>>>>>,
    /// Tests have others than [`STEPS`].
    steps: &'static [Step],
}

impl Stores {
    #[must_use]
    pub fn new(nook: NookDir) -> Self {
        Self {
            nook,
            recorded: Arc::default(),
            tasks: Arc::default(),
            steps: STEPS,
        }
    }

    pub(crate) fn nook(&self) -> &NookDir {
        &self.nook
    }

    /// The channel is signaled after a commit and never before it, so the receivers can then read
    /// what is new. It goes by the name, so the database can also come later.
    #[must_use]
    pub fn subscribe(&self, project: &ProjectName) -> watch::Receiver<()> {
        self.signal(project).subscribe()
    }

    /// The only sender of `project`, or a clone of it.
    fn signal(&self, project: &ProjectName) -> watch::Sender<()> {
        let mut recorded = lock(&self.recorded);
        // This drops the senders that nobody has. The stores are counted first, because one can
        // still give out a receiver until it is closed.
        recorded.retain(|_, signal| signal.sender_count() > 1 || signal.receiver_count() > 0);
        recorded.entry(project.clone()).or_default().clone()
    }

    /// Never makes a database. If there is none, the store is empty and refuses to record anything.
    pub fn open(&self, project: &ProjectName) -> Result<EventStore, Error> {
        self.open_with(project, BUSY_TIMEOUT)
    }

    /// Like [`open`](Self::open), but `patience` is how long this and the store wait for another
    /// connection that has locked the database.
    pub(crate) fn open_with(
        &self,
        project: &ProjectName,
        patience: Duration,
    ) -> Result<EventStore, Error> {
        if has_database(&self.nook, project)? {
            return self.open_file(project, patience);
        }
        let path = self.nook.database(project);
        let conn = Connection::open_in_memory().in_db(&path)?;
        let mut store = EventStore {
            conn: SharedConnection::open(&path, || Ok::<_, Error>(conn))?,
            path,
            recorded: self.signal(project),
            folded: Arc::default(),
        };
        store.create_schema()?;
        let read_only = store.conn.pragma_update(None, "query_only", true);
        read_only.in_db(&store.path)?;
        Ok(store)
    }

    /// Makes the database only if it is certain that there is none. For the first task of a
    /// project, and for what can come before that: a stop, and the issues on GitHub.
    ///
    /// What this creates is readable by its owner only; the mode of what is there is left as it is.
    pub fn create(&self, project: &ProjectName) -> Result<EventStore, Error> {
        if !has_database(&self.nook, project)? {
            self.create_file(project)?;
        }
        self.open_file(project, BUSY_TIMEOUT)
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
        // This is first, so that SQLite does not create the file with the permissions of the umask.
        // Never open an existing one: closing any descriptor of a file drops all POSIX locks that
        // this process holds on it, and another process could then corrupt the database. The new
        // one is closed before another thread can open it.
        let created = alone(&path, || {
            let mut options = OpenOptions::new();
            options.create_new(true).write(true).mode(0o600);
            options.open(&path).map(drop)
        });
        match created {
            Err(source) if source.kind() != io::ErrorKind::AlreadyExists => {
                Err(Error::EventStore {
                    what: format!("could not create {}", path.display()),
                    source: source.into(),
                })
            }
            _ => Ok(()),
        }
    }

    fn open_file(&self, project: &ProjectName, patience: Duration) -> Result<EventStore, Error> {
        let path = self.nook.database(project);
        // The disk of the database can go away right now, and SQLite would make another one.
        let flags = OpenFlags::default() - OpenFlags::SQLITE_OPEN_CREATE;
        let connect = || {
            let conn = Connection::open_with_flags(&path, flags).in_db(&path)?;
            conn.busy_timeout(patience).in_db(&path)?;
            Ok::<_, Error>(conn)
        };
        let conn = SharedConnection::open(&path, || {
            let mut conn = connect()?;
            if convert::is_older(&conn, &path, self.steps)? {
                drop(conn);
                convert::convert(&path, self.steps)?;
                conn = connect()?;
            }
            configure(&conn, &path, patience)?;
            Ok::<_, Error>(conn)
        })?;
        let folded = lock(&self.tasks)
            .entry(project.clone())
            .or_default()
            .clone();
        let mut store = EventStore {
            conn,
            path,
            recorded: self.signal(project),
            folded,
        };
        store.create_schema()?;
        Ok(store)
    }
}

#[derive(Debug)]
pub struct EventStore {
    conn: SharedConnection,
    path: PathBuf,
    recorded: watch::Sender<()>,
    folded: Arc<Mutex<Folded>>,
}

/// The tasks as of the last event that was read.
#[derive(Debug, Default)]
struct Folded {
    /// The number and time of the last event. A database that took the place of this one does not
    /// have both.
    last: Option<(u64, i64)>,
    last_task: Option<TaskId>,
    tasks: BTreeMap<TaskId, Task>,
    links: Links,
    /// The last one of each task that is not closed. It was started while no run was on.
    teardowns: BTreeMap<TaskId, ProcessGroupStarted>,
    stop: Option<Stop>,
    /// Who stopped these tasks since this daemon runs, also if the database could not
    /// [keep](EventStore::keep_stop) that, until their runs have ended.
    stopped: BTreeMap<TaskId, Kept>,
    /// How the last step of these tasks ended, if the database could not
    /// [keep](EventStore::keep_end) that, until it is recorded.
    ended: BTreeMap<TaskId, StateChanged>,
}

impl Folded {
    fn seq(&self) -> u64 {
        self.last.map_or(0, |(seq, _)| seq)
    }

    /// The transaction that `conn` may have open must not have appended an event yet.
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

    fn ensure_may_start(&self, events: &[Event]) -> Result<(), Error> {
        match &self.stop {
            Some(stop) if events.iter().any(lets_start) => {
                Err(Error::ProjectStopped { stop: stop.clone() })
            }
            _ => Ok(()),
        }
    }

    /// The events that `sql` selects with `params` come after the last one.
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

    fn take(&mut self, stored: &StoredEvent, path: &Path) -> bool {
        self.last = Some((stored.seq, stored.recorded_at));
        self.last_task = self.last_task.max(Some(stored.task));
        match stored.read(path) {
            Ok(recorded) => {
                self.note_teardown(&recorded);
                fold_unarranged(&mut self.tasks, &mut self.links, &recorded)
            }
            Err(error) => {
                tracing::error!(task = %stored.task, error = describe(&error), "left out an event");
                let (tasks, links) = (&mut self.tasks, &mut self.links);
                miss(tasks, links, stored.task, &stored.kind, error.to_string())
            }
        }
    }

    fn note_teardown(&mut self, recorded: &RecordedEvent) {
        let id = recorded.task;
        match &recorded.event {
            Event::ProcessGroupStarted(started) => {
                // The run of a task that was dropped meanwhile has a teardown too.
                let is_teardown = started.step == Some(task_log::Step::Teardown.id());
                if is_teardown || self.tasks.get(&id).is_some_and(|it| !it.state.is_active()) {
                    self.teardowns.insert(id, started.clone());
                }
            }
            // A task is closed only once its teardown is over.
            Event::StateChanged(change) if change.to.is_closed() => {
                self.teardowns.remove(&id);
            }
            _ => {}
        }
    }

    fn task(&self, id: TaskId) -> Result<&Task, Error> {
        self.tasks.get(&id).ok_or(Error::TaskNotFound { id })
    }

    /// Leaves out the tasks that it needs and those that wait. `id` is the task, if it is there
    /// already.
    fn hold(&self, limits: &Limits, id: Option<TaskId>, scope: &[PathPattern]) -> Option<Hold> {
        if self.stop.is_some() {
            return Some(Hold::Stopped);
        }
        hold::by_limits(limits, &self.tasks, id).or_else(|| {
            let same_files = hold::same_files(self.tasks.values(), scope);
            (!same_files.is_empty()).then_some(Hold::SameFiles(same_files))
        })
    }

    /// A conversation waits only for the tasks that it [needs](Self::is_met). Another task also
    /// waits if one that is no conversation has waited longer.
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

    /// A teardown that began after somebody looked for them holds the task back too.
    fn hold_of_teardown(&self, limits: &Limits, id: TaskId) -> Option<Hold> {
        let started = self.teardowns.get(&id)?;
        let is_over = limits.teardowns_over.contains(started);
        let group = started.pgid;
        (!is_over).then_some(Hold::Teardown { group })
    }

    fn next_to_start(&self, limits: &Limits) -> Option<&Task> {
        if self.stop.is_some() {
            return None;
        }
        let is_free = hold::by_limits(limits, &self.tasks, None).is_none();
        self.queued()
            .filter(|task| {
                let may_start = || {
                    let teardown = self.hold_of_teardown(limits, task.id);
                    is_free && task.same_files().is_empty() && teardown.is_none()
                };
                task.talks || may_start()
            })
            .filter(|task| self.is_met(&task.after, &task.blocked_by))
            .filter(|task| !task.is_left_in_the_queue())
            .min_by_key(|task| queue::rank(task))
    }

    /// The user named the tasks in `after`, and the issues in `blocked_by` block the task.
    fn is_met(&self, after: &[TaskId], blocked_by: &[Blocker]) -> bool {
        is_met(after, blocked_by, |id| {
            self.tasks.get(&id).map(|task| task.state)
        })
    }

    fn circle(&self, id: TaskId, after: &[TaskId]) -> Option<String> {
        let needs_of = |id| self.tasks.get(&id).map_or_default(Task::needs);
        dependency::circle_of_tasks(id, after, needs_of)
    }

    fn ensure_can_need(&self, id: TaskId, after: &[TaskId]) -> Result<(), Error> {
        if let Some(circle) = self.circle(id, after) {
            return Err(Error::other(format!(
                "the tasks would wait for each other in a circle: {circle}"
            )));
        }
        after.iter().try_for_each(|&id| self.task(id).map(|_| ()))
    }

    /// Changes the tasks that wait or are queued: one that waits is queued once all that it needs
    /// is done and does not conflict, and one that is queued waits again if a part of that is not
    /// done anymore.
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

    fn next_id(&self) -> TaskId {
        let id = self.last_task.map_or(1, |last| last.get() + 1);
        TaskId::new(id).expect("it is not 0")
    }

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

/// `state_of` gives the states of the tasks that `after` and `blocked_by` name.
fn is_met(
    after: &[TaskId],
    blocked_by: &[Blocker],
    state_of: impl Fn(TaskId) -> Option<TaskState>,
) -> bool {
    let needs = dependency::needs(after, blocked_by);
    dependency::holders(&needs, state_of).next().is_none() && !blocked_by.iter().any(Blocker::holds)
}

impl EventStore {
    /// On its own, as [`Stores::open`] does.
    pub fn open(nook: &NookDir, project: &ProjectName) -> Result<Self, Error> {
        Stores::new(nook.clone()).open(project)
    }

    /// On its own, as [`Stores::create`] does.
    pub fn create(nook: &NookDir, project: &ProjectName) -> Result<Self, Error> {
        Stores::new(nook.clone()).create(project)
    }

    fn create_schema(&mut self) -> Result<(), Error> {
        let path = &self.path;
        // Looks first, so that a database that has it is opened without waiting for the
        // write lock.
        if has_schema(&self.conn, path)? {
            return Ok(());
        }
        let tx = begin(&mut self.conn).in_db(path)?;
        if has_schema(&tx, path)? {
            return Ok(());
        }
        tx.execute_batch(SCHEMA).in_db(path)?;
        tx.pragma_update(None, "user_version", VERSION)
            .in_db(path)?;
        tx.commit().in_db(path)
    }

    fn folded(&self) -> Result<MutexGuard<'_, Folded>, Error> {
        let mut folded = lock(&self.folded);
        folded.catch_up(&self.conn, &self.path)?;
        Ok(folded)
    }

    /// Returns `None` if `decide` returns no task.
    ///
    /// Nothing is recorded between what `decide` is given and its events. So of two requests that
    /// need the same state only one gets it.
    ///
    /// What the events mean for the tasks that need this one is committed with them, so a daemon
    /// that starts has nothing to make up for. If they end a run, the [refs](refs_read) that it
    /// read are removed with them.
    ///
    /// Whatever starts an agent or a gate records it here first, so this is where a stopped project
    /// refuses it. The end of a run is recorded here too, so this is where a stop by the user
    /// counts that came before that.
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
            folded.ended.remove(&id);
        }
        self.recorded.send_replace(());
        Ok(task)
    }

    /// `init` gets the task ID, so that the branch and worktree can be named after it.
    ///
    /// The worktree path is compared as it is given, so callers must build it the same way every
    /// time, from [`NookDir::worktrees`].
    pub fn create_task(&mut self, init: impl FnOnce(TaskId) -> TaskCreated) -> Result<Task, Error> {
        self.add_task(|_, id| Ok(init(id)))
    }

    /// Decides in the same transaction whether the task may start. `init` also gets
    /// [`Trigger::RunWaiting`] if a task in `after` is not done, [`Trigger::Run`] if the task
    /// `talks`, or if nothing holds it back and no task is queued, and otherwise
    /// [`Trigger::RunAtLimit`] with what holds it back, so a new task never overtakes a queued one.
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

    /// Like [`EventStore::request_task`]. The task waits for the issues in `blocked_by` too.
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
            if created.worktree.to_str().is_none() {
                return Err(Error::non_utf8_path(&created.worktree));
            }
            tasks.ensure_not_in_use(&created.branch, &created.worktree)?;
            Ok(Some((id, vec![Event::TaskCreated(created)])))
        })?;
        Ok(task.expect("the task was created"))
    }

    /// Queues the task in the same transaction if all that it still needs is done, or lets it wait
    /// again. Nothing is recorded if the task is so already, unless `change` names the priority
    /// that it has from a label, which then stays.
    pub fn reschedule(
        &mut self,
        seen: impl Into<Seen>,
        change: &Reschedule,
    ) -> Result<Task, Error> {
        let seen = seen.into();
        let id = seen.task;
        let has_other_agent = match change.agent.as_deref() {
            Some(agent) => self.history(id)?.agent() != Some(agent),
            None => false,
        };
        let changed = self.append(|tasks| {
            let task = tasks.task(id)?;
            seen.ensure_still(task)?;
            let new = change.of(task)?;
            tasks.ensure_can_need(id, &change.after)?;
            let is_changed = (task.priority, &task.after) != (new.priority, &new.after)
                || has_other_agent
                || (new.sets_priority && task.priority_from == PrioritySource::Labels);
            Ok(is_changed.then(|| (id, vec![Event::Rescheduled(new)])))
        })?;
        changed.map_or_else(|| self.task(id), Ok)
    }

    /// Changes this only if the task still [follows](Task::follows_blockers) the issues. It starts
    /// to wait or stops as in [`EventStore::reschedule`]. If tasks would need each other then,
    /// nothing is recorded, and the circle is returned.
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

    /// Moves the [first](queue::rank) queued task to Preparing, or returns `None` if none may
    /// start. While one of the `limits` is reached, only a conversation may.
    ///
    /// All of it is decided in the transaction that changes the state, so callers on other
    /// connections cannot exceed the limits together, and a task that is cancelled meanwhile is not
    /// started.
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

    /// The store does not judge whether the transition is allowed; it only checks that the task is
    /// still in `change.from`. Only a task that is given up before it starts can have moved between
    /// Waiting and Queued meanwhile. The change is then recorded from the state in which it is now.
    pub fn change_state(&mut self, id: TaskId, change: StateChanged) -> Result<Task, Error> {
        self.change_state_after(id, Vec::new(), change)
    }

    /// Like [`EventStore::change_state`], with the `events` before the change in the same
    /// transaction.
    pub(crate) fn change_state_after(
        &mut self,
        id: TaskId,
        events: Vec<Event>,
        change: StateChanged,
    ) -> Result<Task, Error> {
        self.change_state_within(id, events, |_| Ok(change))
    }

    /// Like [`EventStore::change_state`], and checks in the same transaction that nothing holds the
    /// task back. The `events` come before the change.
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

    /// Records what GitHub said about the merge, if that is new, in the same transaction as
    /// [`EventStore::change_state`].
    pub(crate) fn record_merged(
        &mut self,
        id: TaskId,
        status: Option<PullRequestStatus>,
        change: StateChanged,
    ) -> Result<Task, Error> {
        let observed = status.map(|status| Event::PullRequestObserved(Box::new(status)));
        self.change_state_after(id, observed.into_iter().collect(), change)
    }

    /// Decides in the same transaction whether the task may start, as [`EventStore::request_task`]
    /// does. `talks` is whether the new run is a conversation, and `init` gets what keeps it from
    /// starting. The `events` come before the change.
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

    fn change_state_within(
        &mut self,
        id: TaskId,
        mut events: Vec<Event>,
        init: impl FnOnce(&Folded) -> Result<StateChanged, Error>,
    ) -> Result<Task, Error> {
        let task = self.append(|tasks| {
            let task = tasks.task(id)?;
            let mut change = init(tasks)?;
            // Whether it is Waiting or Queued comes from other tasks, and they end also while this
            // one is given up.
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

    /// `decide` gets the task as it is at that moment. Returns the task as it is right after that.
    pub(crate) fn record_checked(
        &mut self,
        id: TaskId,
        decide: impl FnOnce(&Task) -> Result<Option<Event>, Error>,
    ) -> Result<Task, Error> {
        self.record_all_checked(id, |task| Ok(decide(task)?.into_iter().collect()))
    }

    /// The same for several events at once.
    pub(crate) fn record_all_checked(
        &mut self,
        id: TaskId,
        decide: impl FnOnce(&Task) -> Result<Vec<Event>, Error>,
    ) -> Result<Task, Error> {
        let changed = self.append(|tasks| {
            let events = decide(tasks.task(id)?)?;
            Ok((!events.is_empty()).then_some((id, events)))
        })?;
        changed.map_or_else(|| self.task(id), Ok)
    }

    /// Nook is about to ask GitHub for what `started` says. It may only if the task is as it was
    /// judged and [`Task::merge_by_nook`] still says so in this moment, in which a person can hold
    /// it back or stop the project. Returns whether it may.
    ///
    /// After an answer that got lost, the same is not recorded again.
    pub(crate) fn record_merge_started(
        &mut self,
        id: TaskId,
        started: MergeStarted,
        is_as_judged: impl FnOnce(&Task) -> bool,
    ) -> Result<bool, Error> {
        let mut may = false;
        self.append(|folded| {
            let task = folded.task(id)?;
            may = task.merge_by_nook(folded.stop.is_some()) == ByNook::Now && is_as_judged(task);
            let is_new = may && !task.has_begun_to_merge();
            Ok(is_new.then(|| (id, vec![Event::MergeStarted(started)])))
        })?;
        Ok(may)
    }

    pub fn task(&self, id: TaskId) -> Result<Task, Error> {
        self.folded()?.task(id).cloned()
    }

    pub fn has_queued(&self) -> Result<bool, Error> {
        Ok(self.folded()?.queued().next().is_some())
    }

    /// What the machine lacks, if that is what holds back the queued tasks that are no
    /// conversations.
    pub(crate) fn no_room(&self, limits: &Limits) -> Result<Option<Hold>, Error> {
        let folded = self.folded()?;
        let needs_none = |task: &Task| task.talks || task.is_left_in_the_queue();
        if folded.stop.is_some() || folded.queued().all(needs_none) {
            return Ok(None);
        }
        let hold = hold::by_limits(limits, &folded.tasks, None);
        Ok(hold.filter(Hold::is_no_room))
    }

    /// The teardowns to look for before queued tasks [start](EventStore::start_next). Any task that
    /// does not run can be queued by then.
    pub(crate) fn teardowns(&self) -> Result<Vec<(Task, ProcessGroupStarted)>, Error> {
        let folded = self.folded()?;
        let of_task = |(id, started): (&TaskId, &ProcessGroupStarted)| {
            let task = folded.tasks.get(id).filter(|it| !it.state.is_active())?;
            Some((task.clone(), started.clone()))
        };
        Ok(folded.teardowns.iter().filter_map(of_task).collect())
    }

    /// The queued tasks that wait for their teardown.
    pub(crate) fn held_by_teardown(&self, limits: &Limits) -> Result<Vec<TeardownLeft>, Error> {
        let folded = self.folded()?;
        let left = { folded.queued() }
            .filter(|task| !task.talks)
            .filter_map(|task| match folded.hold_of_teardown(limits, task.id)? {
                Hold::Teardown { group } => Some(TeardownLeft {
                    task: task.id,
                    group,
                }),
                _ => None,
            });
        Ok(left.collect())
    }

    pub fn tasks(&self) -> Result<Vec<Task>, Error> {
        Ok(self.folded()?.tasks.values().cloned().collect())
    }

    /// The oldest is first. A task that does not exist has no events.
    pub fn events(&self, id: TaskId) -> Result<Vec<RecordedEvent>, Error> {
        read_events(&self.conn, &self.path, EVENTS_OF_TASK, [id.get()])
    }

    /// The place of [what Git ignored](crate::records::task::history::History::ignored_before) in
    /// the worktree of the task.
    pub(crate) fn ignored_at(&self, id: TaskId) -> PathBuf {
        self.path.with_file_name(format!("ignored-{id}"))
    }

    /// Returns the events after `seq`, oldest first. 0 starts at the first event.
    pub fn events_after(&self, seq: u64, limit: usize) -> Result<Vec<RecordedEvent>, Error> {
        read_events(&self.conn, &self.path, EVENTS_AFTER, params![seq, limit])
    }

    pub(crate) fn events_of_kind(&self, kind: &str) -> Result<Vec<RecordedEvent>, Error> {
        read_events(&self.conn, &self.path, EVENTS_OF_KIND, [kind])
    }

    /// The number is 0 if there is no event.
    pub fn last_seq(&self) -> Result<u64, Error> {
        Ok(self.folded()?.seq())
    }

    /// Each task is as it was after the event `seq`.
    pub(crate) fn tasks_after(&self, seq: u64) -> Result<BTreeMap<TaskId, Task>, Error> {
        let mut folded = Folded::default();
        folded.take_all(&self.conn, &self.path, EVENTS_UP_TO, [seq])?;
        Ok(folded.tasks)
    }

    pub fn snapshot(&self) -> Result<Snapshot, Error> {
        let folded = self.folded()?;
        Ok(Snapshot {
            seq: folded.seq(),
            tasks: folded.tasks.values().cloned().collect(),
        })
    }

    /// Conversations use none.
    pub fn used_slots(&self) -> Result<u32, Error> {
        let used = hold::used_slots(&self.folded()?.tasks);
        Ok(u32::try_from(used).unwrap_or(u32::MAX))
    }

    /// Refuses a run that takes a slot at once, for the reason that
    /// [`EventStore::change_state_in_slot`] would name.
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

    /// Leaves out the tasks that it needs and its [closed pull
    /// request](Task::is_left_in_the_queue).
    pub(crate) fn hold(&self, limits: &Limits, id: TaskId) -> Result<Option<Hold>, Error> {
        let folded = self.folded()?;
        let task = folded.task(id)?;
        let hold = folded.hold(limits, Some(id), &task.scope);
        let hold = hold.or_else(|| folded.hold_of_teardown(limits, id));
        // A stop is all that holds back a conversation.
        Ok(hold.filter(|hold| !task.talks || *hold == Hold::Stopped))
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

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
            "the database {database} {}{VERSION}; upgrade nook",
            readable::too_new(version)
        ))),
    }
}

fn configure(conn: &Connection, path: &Path, patience: Duration) -> Result<(), Error> {
    has_schema(conn, path)?;
    // SQLite does not call the busy handler when another connection is setting up the WAL, which it
    // does whenever the last connection of a database has closed and a new one opens. Opens at the
    // same moment would then fail.
    let deadline = Instant::now() + patience;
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
    // The switch to WAL of a new database ends without a lock.
    has_schema(conn, path).map(drop)
}

fn begin(conn: &mut Connection) -> rusqlite::Result<Transaction<'_>> {
    // The database in memory of a project without one refuses a transaction that is to write.
    let is_in_memory = conn.path().is_none_or(str::is_empty);
    conn.transaction_with_behavior(if is_in_memory {
        TransactionBehavior::Deferred
    } else {
        TransactionBehavior::Immediate
    })
}

fn insert(tx: &Transaction<'_>, id: TaskId, event: Event) -> rusqlite::Result<RecordedEvent> {
    let recorded_at = to_millis(SystemTime::now());
    let (kind, data) =
        encode(&event).map_err(|error| rusqlite::Error::ToSqlConversionFailure(error.into()))?;
    let seq = tx.query_row(
        "INSERT INTO events (task_id, kind, data, recorded_at) VALUES (?1, ?2, ?3, ?4) \
         RETURNING seq",
        params![id.get(), kind, data, recorded_at],
        |row| row.get(0),
    )?;
    Ok(RecordedEvent {
        seq,
        task: id,
        recorded_at: from_millis(recorded_at),
        event,
    })
}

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

fn decode(kind: &str, data: &str) -> serde_json::Result<Event> {
    let kind = Value::from(kind);
    serde_json::from_str(&format!(r#"{{"kind":{kind},"data":{data}}}"#))
}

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

/// The events come in the order of the query, which is that of their sequence numbers.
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
                task: task_id(row, 1)?,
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

/// The advice for an error that trying again does not end. Empty for another one, such as a full
/// disk.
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

fn task_id(row: &rusqlite::Row<'_>, column: usize) -> rusqlite::Result<TaskId> {
    TaskId::new(row.get(column)?).ok_or(rusqlite::Error::IntegralValueOutOfRange(column, 0))
}

#[cfg(test)]
mod tests;
