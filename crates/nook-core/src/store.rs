//! The event store of a project, `~/.nook/projects/<project>/nook.db`.
//!
//! Everything that happens to a task is appended to the `events` table, which
//! is never updated or deleted from; triggers reject both. The `tasks` table
//! holds the current state of every task for fast queries. It is derived from
//! the events, is updated in the same transaction as each append, and can be
//! rebuilt from the events alone with [`EventStore::rebuild`].
//!
//! The schema is versioned with `PRAGMA user_version`. Opening the store
//! applies the migrations the database has not seen yet.

mod error;

use std::collections::BTreeMap;
use std::fs::{DirBuilder, OpenOptions};
use std::io;
use std::num::NonZeroUsize;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

pub use error::StoreError;
use rusqlite::types::Type;
use rusqlite::{
    Connection, ErrorCode, OptionalExtension, Params, Row, TransactionBehavior, params,
};
use serde::de::DeserializeOwned;
use serde_json::Value;
use tokio::sync::watch;

use crate::Error;
use crate::event::{
    AgentNote, AgentPrompted, CheckResult, CheckStarted, CheckWaiting, ChecksPlanned,
    CommitRecorded, ConfigRecorded, DiffSummary, Event, IssueOpened, ProcessGroupStarted,
    PullRequest, PushFailed, RecordedEvent, RefsChanged, Risk, SignalsFound, StateChanged,
    TaskCreated, WorktreeCreated, WorktreePrepared, current_run, from_millis, to_millis,
};
use crate::paths::NookDir;
use crate::project::ProjectName;
use crate::pull_request::PullRequestStatus;
use crate::recheck::RecheckError;
use crate::task::{Task, TaskError, TaskId, TaskState, TaskTitle};
use crate::transition::Trigger;
use crate::worktree::WorktreeError;

/// How long to wait for another connection to release the database.
const BUSY_TIMEOUT: Duration = Duration::from_secs(5);

/// How long to wait before the switch to WAL mode is tried again after another
/// connection held it up.
const WAL_RETRY: Duration = Duration::from_millis(5);

/// The schema migrations, in order. Migration `n` (from 0) takes the database
/// from `user_version` `n` to `n + 1`. Never edit or remove a migration that
/// has been released; add a new one instead. A new kind of event needs a new
/// migration too, even an empty one; see [`crate::event`].
const MIGRATIONS: &[&str] = &[
    r"
CREATE TABLE events (
    seq INTEGER PRIMARY KEY,
    task_id INTEGER NOT NULL,
    kind TEXT NOT NULL,
    data TEXT NOT NULL,
    recorded_at INTEGER NOT NULL
) STRICT;

CREATE INDEX events_by_task ON events (task_id, seq);

CREATE TRIGGER events_are_not_updated BEFORE UPDATE ON events
BEGIN
    SELECT RAISE(ABORT, 'events are append-only');
END;

CREATE TRIGGER events_are_not_deleted BEFORE DELETE ON events
BEGIN
    SELECT RAISE(ABORT, 'events are append-only');
END;

CREATE TABLE tasks (
    id INTEGER PRIMARY KEY,
    branch TEXT NOT NULL,
    worktree TEXT NOT NULL,
    state TEXT NOT NULL,
    reason TEXT NOT NULL,
    created_at INTEGER NOT NULL
) STRICT;

CREATE UNIQUE INDEX tasks_by_active_branch ON tasks (branch) WHERE state <> 'cleaned';
CREATE UNIQUE INDEX tasks_by_active_worktree ON tasks (worktree) WHERE state <> 'cleaned';
",
    // The `process_group_started` event.
    "",
    // The `worktree_prepared` event.
    "",
    // The `refs_changed` event.
    "",
    // `config_commit` instead of `base_commit` in the `check_result` event.
    "",
    // The `check_started` event, and what a client that follows the project
    // shows: the prompt, when the state began, and the check that runs.
    r"
ALTER TABLE tasks ADD COLUMN prompt TEXT;
ALTER TABLE tasks ADD COLUMN state_since INTEGER NOT NULL DEFAULT 0;
ALTER TABLE tasks ADD COLUMN running_check TEXT;

UPDATE tasks SET
    prompt = (
        SELECT json_extract(data, '$.prompt') FROM events
        WHERE task_id = tasks.id AND kind = 'task_created'
        ORDER BY seq DESC LIMIT 1
    ),
    state_since = COALESCE((
        SELECT recorded_at FROM events
        WHERE task_id = tasks.id AND kind IN ('task_created', 'state_changed')
        ORDER BY seq DESC LIMIT 1
    ), 0);
",
    // The `agent_prompted` event.
    "",
    // The `signals_found` event and the state `needs_review`.
    "",
    // The state before the current one, which a client that follows the
    // project shows.
    r"
ALTER TABLE tasks ADD COLUMN previous_state TEXT;

UPDATE tasks SET previous_state = (
    SELECT json_extract(data, '$.from') FROM events
    WHERE task_id = tasks.id AND kind = 'state_changed'
    ORDER BY seq DESC LIMIT 1
);
",
    // The `config_recorded` event and the signal `no_gate`.
    "",
    // The signal `gate_not_passed`.
    "",
    // The signal `protected_file_changed`.
    "",
    // The `risk_judged` event and the signal `high_risk`.
    "",
    // The signal `result_changed`.
    "",
    // `interactive` in the `task_created` event, which an older nook would
    // ignore and run the agent without a terminal.
    "",
    // The `scope` in the `task_created` event, which an older nook would ignore.
    "",
    // The `worktree_created` event and `retry` in the `state_changed` event. An
    // older nook would create a worktree for a retry.
    "",
    // The signals `test_weakened` and `tests_not_compared`.
    "",
    // The signal `ref_changed`.
    "",
    // Whether the user talks to the agent, which a client that follows the project
    // shows.
    r"
ALTER TABLE tasks ADD COLUMN interactive INTEGER NOT NULL DEFAULT 0;

UPDATE tasks SET interactive = COALESCE((
    SELECT json_extract(data, '$.interactive') FROM events
    WHERE task_id = tasks.id AND kind = 'task_created'
    ORDER BY seq DESC LIMIT 1
), 0);
",
    // The `pull_request_recorded` event, and what decides whether a pull request
    // can be opened. A last diff without files means that nothing changed.
    r"
ALTER TABLE tasks ADD COLUMN commit_hash TEXT;
ALTER TABLE tasks ADD COLUMN pull_request TEXT;

UPDATE tasks SET commit_hash = (
    SELECT CASE
        WHEN last.kind = 'commit_recorded' OR json_array_length(last.data, '$.files') > 0 THEN (
            SELECT json_extract(data, '$.commit') FROM events
            WHERE task_id = tasks.id AND kind = 'commit_recorded'
            ORDER BY seq DESC LIMIT 1
        )
    END
    FROM events AS last
    WHERE last.task_id = tasks.id AND last.kind IN ('commit_recorded', 'diff_summary_recorded')
    ORDER BY last.seq DESC LIMIT 1
);
",
    // `interactive` in the `retry` of the `state_changed` event, and one that moves
    // a task that has ended to Running. An older nook would not know that the user
    // talks to the agent.
    "",
    // The state `dropped`, whose tasks hold no branch and no worktree either.
    r"
DROP INDEX tasks_by_active_branch;
DROP INDEX tasks_by_active_worktree;
CREATE UNIQUE INDEX tasks_by_active_branch ON tasks (branch)
    WHERE state NOT IN ('cleaned', 'dropped');
CREATE UNIQUE INDEX tasks_by_active_worktree ON tasks (worktree)
    WHERE state NOT IN ('cleaned', 'dropped');
",
    // The `issue` in the `task_created` event, which an older nook would ignore.
    "ALTER TABLE tasks ADD COLUMN issue TEXT;",
    // The `pull_request_observed` and `pull_request_unreachable` events, and the state
    // `merged`, whose tasks hold no branch and no worktree either.
    r"
ALTER TABLE tasks ADD COLUMN pull_request_status TEXT;
ALTER TABLE tasks ADD COLUMN pull_request_unreachable TEXT;

DROP INDEX tasks_by_active_branch;
DROP INDEX tasks_by_active_worktree;
CREATE UNIQUE INDEX tasks_by_active_branch ON tasks (branch)
    WHERE state NOT IN ('cleaned', 'dropped', 'merged');
CREATE UNIQUE INDEX tasks_by_active_worktree ON tasks (worktree)
    WHERE state NOT IN ('cleaned', 'dropped', 'merged');
",
    // The `push_failed` event.
    "ALTER TABLE tasks ADD COLUMN push_failed TEXT;",
    // `fix` in the `retry` of the `state_changed` event, and one that moves a task from
    // Passed to Preparing. An older nook would push no other pull request for it.
    "",
    // The `title` in the `task_created` event, which an older nook would ignore.
    "ALTER TABLE tasks ADD COLUMN title TEXT;",
    // The `note_left` event and the signal `note_left`.
    "ALTER TABLE tasks ADD COLUMN note TEXT;",
    // The `check_waiting` event, and `exclusive` in the gates of the `config_recorded`
    // event.
    "ALTER TABLE tasks ADD COLUMN waiting_check TEXT;",
    // The `checks_planned` event.
    "",
];

/// The events of one task. A separate query from [`ALL_EVENTS`], because
/// `?1 IS NULL OR task_id = ?1` would keep SQLite from using `events_by_task`.
const EVENTS_OF_TASK: &str = "SELECT seq, task_id, kind, data, recorded_at FROM events \
                              WHERE task_id = ?1 ORDER BY seq";
const ALL_EVENTS: &str = "SELECT seq, task_id, kind, data, recorded_at FROM events ORDER BY seq";
const EVENTS_AFTER: &str = "SELECT seq, task_id, kind, data, recorded_at FROM events \
                            WHERE seq > ?1 ORDER BY seq LIMIT ?2";
/// The events that [`current_run`] counts, of every task.
const STATE_CHANGES: &str = "SELECT seq, task_id, kind, data, recorded_at FROM events \
                             WHERE kind = 'state_changed' ORDER BY seq";

/// The columns of the tasks table, in the order `task_from_row` reads them and
/// `apply_to_tasks` binds them.
const TASK_COLUMNS: &str = "id, branch, worktree, state, reason, created_at, prompt, state_since, running_check, \
     previous_state, interactive, commit_hash, pull_request, issue, \
     pull_request_status, pull_request_unreachable, push_failed, title, note, waiting_check";

/// The tasks of a project and the last event they are derived from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snapshot {
    /// The sequence number of the last event, or 0 if there is none.
    pub seq: u64,
    /// The current state of every task and its [`current_run`], ordered by ID.
    pub tasks: Vec<(Task, u32)>,
}

/// The event store of one project.
#[derive(Debug)]
pub struct EventStore {
    conn: Connection,
    path: PathBuf,
    /// Signaled after every commit that appended an event.
    recorded: watch::Sender<()>,
}

impl EventStore {
    /// Opens the database of `project`, creating it and its directory if they
    /// do not exist, and applies pending migrations. A directory or file that
    /// `open` creates is readable by its owner only; the mode of an existing one
    /// is left as it is.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::CreateDatabase`] if the directory or file cannot be
    /// created, [`StoreError::DatabaseTooNew`] if a newer nook has migrated the
    /// database, and [`StoreError::Database`] if SQLite fails.
    pub fn open(nook: &NookDir, project: &ProjectName) -> Result<Self, Error> {
        Self::open_signaling(nook, project, watch::Sender::new(()))
    }

    /// Opens the database as [`EventStore::open`] does, and signals `recorded`
    /// after every commit that appends an event, never before it. The
    /// receivers of the channel can then read what is new from the store.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`EventStore::open`].
    pub fn open_signaling(
        nook: &NookDir,
        project: &ProjectName,
        recorded: watch::Sender<()>,
    ) -> Result<Self, Error> {
        let dir = nook.project_dir(project);
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&dir)
            .map_err(|source| StoreError::CreateDatabase { path: dir, source })?;
        let path = nook.database(project);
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
                return Err(StoreError::CreateDatabase { path, source }.into());
            }
            _ => {}
        }
        let conn = Connection::open(&path).in_db(&path)?;
        let mut store = Self {
            conn,
            path,
            recorded,
        };
        store.configure().in_db(&store.path)?;
        store.migrate()?;
        Ok(store)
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

    fn migrate(&mut self) -> Result<(), Error> {
        let supported = u32::try_from(MIGRATIONS.len()).expect("there are few migrations");
        let path = &self.path;
        let user_version =
            |conn: &Connection| conn.pragma_query_value(None, "user_version", |row| row.get(0));
        let needs_migration = |version: u32| -> Result<bool, Error> {
            if version > supported {
                return Err(StoreError::DatabaseTooNew {
                    path: path.clone(),
                    version,
                    supported,
                }
                .into());
            }
            Ok(version < supported)
        };
        // Read the version first so that an up-to-date database is opened
        // without waiting for the write lock.
        if !needs_migration(user_version(&self.conn).in_db(path)?)? {
            return Ok(());
        }
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .in_db(path)?;
        // Another connection may have migrated the database meanwhile.
        let version = user_version(&tx).in_db(path)?;
        if !needs_migration(version)? {
            return Ok(());
        }
        for migration in &MIGRATIONS[version as usize..] {
            tx.execute_batch(migration).in_db(path)?;
        }
        tx.pragma_update(None, "user_version", supported)
            .in_db(path)?;
        tx.commit().in_db(path)?;
        tracing::info!(
            database = %path.display(),
            from = version,
            to = supported,
            "migrated the database"
        );
        Ok(())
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
    /// Returns [`Error::NonUtf8Path`] if the worktree path is not UTF-8,
    /// [`WorktreeError::BranchInUse`] or [`WorktreeError::WorktreeInUse`] if a task that has
    /// not been closed already uses the branch or the worktree, and
    /// [`StoreError::Database`] if SQLite fails.
    pub fn create_task(&mut self, init: impl FnOnce(TaskId) -> TaskCreated) -> Result<Task, Error> {
        self.create(|_, _, id| Ok(init(id)))
    }

    /// Creates a task like [`EventStore::create_task`], and decides in the same
    /// transaction whether it may start. `init` is also given
    /// [`Trigger::Run`] if fewer than `limit` tasks are active and none is
    /// queued, and [`Trigger::RunAtLimit`] otherwise, so a new task never
    /// overtakes a queued one.
    ///
    /// # Errors
    ///
    /// Returns the error of `init` and the errors of
    /// [`EventStore::create_task`].
    pub fn request_task(
        &mut self,
        limit: NonZeroUsize,
        init: impl FnOnce(TaskId, Trigger) -> Result<TaskCreated, Error>,
    ) -> Result<Task, Error> {
        self.create(|tx, path, id| {
            init(
                id,
                if may_start(tx, limit).in_db(path)? {
                    Trigger::Run
                } else {
                    Trigger::RunAtLimit
                },
            )
        })
    }

    /// Moves the queued task that has waited longest to Preparing and returns
    /// it, or returns `None` if `limit` tasks are active or none is queued.
    ///
    /// Both are decided in the transaction that changes the state, so callers
    /// on other connections cannot exceed the limit together, and a task that
    /// is cancelled meanwhile is not started.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::Database`] if SQLite fails.
    pub fn start_next(&mut self, limit: NonZeroUsize) -> Result<Option<Task>, Error> {
        let path = &self.path;
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .in_db(path)?;
        if !has_free_slot(&tx, limit).in_db(path)? {
            return Ok(None);
        }
        let Some(task) = first_queued(&tx).in_db(path)? else {
            return Ok(None);
        };
        let change = StateChanged::new(
            task.state,
            Trigger::SlotFreed,
            "a slot became free".to_owned(),
        )?;
        append(&tx, task.id, &Event::StateChanged(change)).in_db(path)?;
        let task = written_task(&tx, path, task.id)?;
        tx.commit().in_db(path)?;
        self.recorded.send_replace(());
        Ok(Some(task))
    }

    fn create(
        &mut self,
        init: impl FnOnce(&Connection, &Path, TaskId) -> Result<TaskCreated, Error>,
    ) -> Result<Task, Error> {
        let path = &self.path;
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .in_db(path)?;
        let id: TaskId = tx
            .query_row(
                "SELECT COALESCE(MAX(task_id), 0) + 1 FROM events",
                [],
                |row| row.get(0),
            )
            .in_db(path)?;
        let created = init(&tx, path, id)?;
        if created.worktree.to_str().is_none() {
            return Err(Error::NonUtf8Path {
                path: created.worktree,
            });
        }
        ensure_not_in_use(&tx, path, &created.branch, &created.worktree)?;
        append(&tx, id, &Event::TaskCreated(created)).in_db(path)?;
        let task = written_task(&tx, path, id)?;
        tx.commit().in_db(path)?;
        self.recorded.send_replace(());
        Ok(task)
    }

    /// Moves a task from `change.from` to `change.to`.
    ///
    /// The store does not judge whether the transition is allowed; it only
    /// checks that the task is still in `change.from`, so that a change made
    /// from an outdated view of the task is rejected.
    ///
    /// # Errors
    ///
    /// Returns [`TaskError::TaskNotFound`] if there is no such task,
    /// [`TaskError::TaskStateMismatch`] if the task is not in `change.from`,
    /// [`WorktreeError::BranchInUse`] or [`WorktreeError::WorktreeInUse`] if a closed task
    /// would become active while another active task uses its branch or
    /// worktree, and [`StoreError::Database`] if SQLite fails.
    pub fn change_state(&mut self, id: TaskId, change: StateChanged) -> Result<Task, Error> {
        self.change_state_within(id, |_, _| Ok(change))
    }

    /// Moves a task like [`EventStore::change_state`], and checks in the same
    /// transaction that fewer than `limit` tasks are active before it moves.
    ///
    /// # Errors
    ///
    /// Returns [`RecheckError::NoFreeSlot`] if `limit` tasks are active, and the errors
    /// of [`EventStore::change_state`].
    pub fn change_state_in_slot(
        &mut self,
        id: TaskId,
        change: StateChanged,
        limit: NonZeroUsize,
    ) -> Result<Task, Error> {
        self.change_state_within(id, |tx, path| {
            if has_free_slot(tx, limit).in_db(path)? {
                Ok(change)
            } else {
                Err(RecheckError::NoFreeSlot { limit }.into())
            }
        })
    }

    /// Moves a task that has ended like [`EventStore::change_state`], and decides
    /// in the same transaction whether it may start, as
    /// [`EventStore::request_task`] does. `init` is given whether it may.
    ///
    /// # Errors
    ///
    /// Returns the error of `init` and the errors of
    /// [`EventStore::change_state`].
    pub fn request_retry(
        &mut self,
        id: TaskId,
        limit: NonZeroUsize,
        init: impl FnOnce(bool) -> Result<StateChanged, Error>,
    ) -> Result<Task, Error> {
        self.change_state_within(id, |tx, path| init(may_start(tx, limit).in_db(path)?))
    }

    fn change_state_within(
        &mut self,
        id: TaskId,
        init: impl FnOnce(&Connection, &Path) -> Result<StateChanged, Error>,
    ) -> Result<Task, Error> {
        let path = &self.path;
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .in_db(path)?;
        let task = find_task(&tx, id)
            .in_db(path)?
            .ok_or(TaskError::TaskNotFound { id })?;
        let change = init(&tx, path)?;
        if task.state != change.from {
            return Err(TaskError::TaskStateMismatch {
                id,
                expected: change.from,
                actual: task.state,
            }
            .into());
        }
        if task.state.is_closed() && !change.to.is_closed() {
            ensure_not_in_use(&tx, path, &task.branch, &task.worktree)?;
        }
        append(&tx, id, &Event::StateChanged(change)).in_db(path)?;
        let task = written_task(&tx, path, id)?;
        tx.commit().in_db(path)?;
        self.recorded.send_replace(());
        Ok(task)
    }

    /// Records which checks the run of a task is to have.
    ///
    /// # Errors
    ///
    /// Returns [`TaskError::TaskNotFound`] if there is no such task and
    /// [`StoreError::Database`] if SQLite fails.
    pub fn record_checks_planned(
        &mut self,
        id: TaskId,
        planned: ChecksPlanned,
    ) -> Result<(), Error> {
        self.record(id, &Event::ChecksPlanned(planned))
    }

    /// Records that a check is about to run.
    ///
    /// # Errors
    ///
    /// Returns [`TaskError::TaskNotFound`] if there is no such task and
    /// [`StoreError::Database`] if SQLite fails.
    pub fn record_check_started(&mut self, id: TaskId, started: CheckStarted) -> Result<(), Error> {
        self.record(id, &Event::CheckStarted(started))
    }

    /// Records that a check waits for that of another task.
    ///
    /// # Errors
    ///
    /// Returns [`TaskError::TaskNotFound`] if there is no such task and
    /// [`StoreError::Database`] if SQLite fails.
    pub fn record_check_waiting(&mut self, id: TaskId, waiting: CheckWaiting) -> Result<(), Error> {
        self.record(id, &Event::CheckWaiting(waiting))
    }

    /// Records the result of a check.
    ///
    /// # Errors
    ///
    /// Returns [`TaskError::TaskNotFound`] if there is no such task and
    /// [`StoreError::Database`] if SQLite fails.
    pub fn record_check(&mut self, id: TaskId, result: CheckResult) -> Result<(), Error> {
        self.record(id, &Event::CheckResult(result))
    }

    /// Records the commit that holds the changes of a task.
    ///
    /// # Errors
    ///
    /// Returns [`TaskError::TaskNotFound`] if there is no such task and
    /// [`StoreError::Database`] if SQLite fails.
    pub fn record_commit(&mut self, id: TaskId, commit: CommitRecorded) -> Result<(), Error> {
        self.record(id, &Event::CommitRecorded(commit))
    }

    /// Records the changes of a task against its base.
    ///
    /// # Errors
    ///
    /// Returns [`TaskError::TaskNotFound`] if there is no such task and
    /// [`StoreError::Database`] if SQLite fails.
    pub fn record_diff_summary(&mut self, id: TaskId, summary: DiffSummary) -> Result<(), Error> {
        self.record(id, &Event::DiffSummaryRecorded(summary))
    }

    /// Records that a process group was started for a task.
    ///
    /// # Errors
    ///
    /// Returns [`TaskError::TaskNotFound`] if there is no such task and
    /// [`StoreError::Database`] if SQLite fails.
    pub fn record_process_group(
        &mut self,
        id: TaskId,
        started: ProcessGroupStarted,
    ) -> Result<(), Error> {
        self.record(id, &Event::ProcessGroupStarted(started))
    }

    /// Records that the branch and the worktree of a task were created.
    ///
    /// # Errors
    ///
    /// Returns [`TaskError::TaskNotFound`] if there is no such task and
    /// [`StoreError::Database`] if SQLite fails.
    pub(crate) fn record_worktree_created(
        &mut self,
        id: TaskId,
        created: WorktreeCreated,
    ) -> Result<(), Error> {
        self.record(id, &Event::WorktreeCreated(created))
    }

    /// Records what nook put in the worktree of a task.
    ///
    /// # Errors
    ///
    /// Returns [`TaskError::TaskNotFound`] if there is no such task and
    /// [`StoreError::Database`] if SQLite fails.
    pub(crate) fn record_prepared(
        &mut self,
        id: TaskId,
        prepared: WorktreePrepared,
    ) -> Result<(), Error> {
        self.record(id, &Event::WorktreePrepared(prepared))
    }

    /// Records that refs other than the task branch, or shared Git settings,
    /// changed while the agent or the checks of a task ran.
    ///
    /// # Errors
    ///
    /// Returns [`TaskError::TaskNotFound`] if there is no such task and
    /// [`StoreError::Database`] if SQLite fails.
    pub(crate) fn record_refs_changed(
        &mut self,
        id: TaskId,
        changed: RefsChanged,
    ) -> Result<(), Error> {
        self.record(id, &Event::RefsChanged(changed))
    }

    /// Records the whole text that the agent of a task gets.
    ///
    /// # Errors
    ///
    /// Returns [`TaskError::TaskNotFound`] if there is no such task and
    /// [`StoreError::Database`] if SQLite fails.
    pub fn record_agent_prompt(
        &mut self,
        id: TaskId,
        prompted: AgentPrompted,
    ) -> Result<(), Error> {
        self.record(id, &Event::AgentPrompted(prompted))
    }

    /// Records the note that the agent of a task left.
    ///
    /// # Errors
    ///
    /// Returns [`TaskError::TaskNotFound`] if there is no such task and
    /// [`StoreError::Database`] if SQLite fails.
    pub(crate) fn record_note(&mut self, id: TaskId, note: AgentNote) -> Result<(), Error> {
        self.record(id, &Event::NoteLeft(note))
    }

    /// Records the issue that the user opened from a note.
    ///
    /// # Errors
    ///
    /// Returns [`TaskError::TaskNotFound`] if there is no such task and
    /// [`StoreError::Database`] if SQLite fails.
    pub(crate) fn record_issue(&mut self, id: TaskId, opened: IssueOpened) -> Result<(), Error> {
        self.record(id, &Event::IssueOpened(opened))
    }

    /// Records the configuration that a task runs with.
    ///
    /// # Errors
    ///
    /// Returns [`TaskError::TaskNotFound`] if there is no such task and
    /// [`StoreError::Database`] if SQLite fails.
    pub(crate) fn record_config(
        &mut self,
        id: TaskId,
        config: ConfigRecorded,
    ) -> Result<(), Error> {
        self.record(id, &Event::ConfigRecorded(config))
    }

    /// Records the risk of a task.
    ///
    /// # Errors
    ///
    /// Returns [`TaskError::TaskNotFound`] if there is no such task and
    /// [`StoreError::Database`] if SQLite fails.
    pub fn record_risk(&mut self, id: TaskId, risk: Risk) -> Result<(), Error> {
        self.record(id, &Event::RiskJudged(risk))
    }

    /// Records every signal that was found for a task.
    ///
    /// # Errors
    ///
    /// Returns [`TaskError::TaskNotFound`] if there is no such task and
    /// [`StoreError::Database`] if SQLite fails.
    pub fn record_signals(&mut self, id: TaskId, found: SignalsFound) -> Result<(), Error> {
        self.record(id, &Event::SignalsFound(found))
    }

    /// Records the pull request that has the changes of a task.
    ///
    /// # Errors
    ///
    /// Returns [`TaskError::TaskNotFound`] if there is no such task and
    /// [`StoreError::Database`] if SQLite fails.
    pub fn record_pull_request(
        &mut self,
        id: TaskId,
        pull_request: PullRequest,
    ) -> Result<(), Error> {
        self.record(id, &Event::PullRequestRecorded(pull_request))
    }

    /// Records the pull request that a commit of a task was pushed to, and what is left
    /// of its `status` after that.
    pub(crate) fn record_push(
        &mut self,
        id: TaskId,
        pull_request: PullRequest,
        status: Option<PullRequestStatus>,
    ) -> Result<(), Error> {
        let status = status.map(|status| Event::PullRequestObserved(Box::new(status)));
        let events: Vec<Event> = [Event::PullRequestRecorded(pull_request)]
            .into_iter()
            .chain(status)
            .collect();
        self.record_if(id, &events, |_| true)
    }

    /// Records what GitHub said about `pull_request`, or that it does not answer, unless
    /// the task has been pushed since it was asked.
    ///
    /// # Errors
    ///
    /// Returns [`TaskError::TaskNotFound`] if there is no such task and
    /// [`StoreError::Database`] if SQLite fails.
    pub fn record_about_pull_request(
        &mut self,
        id: TaskId,
        pull_request: &PullRequest,
        event: Event,
    ) -> Result<(), Error> {
        self.record_if(id, &[event], |task| {
            task.pull_request.as_ref() == Some(pull_request)
        })
    }

    /// Records that Nook could not push a task on its own, unless the task is not Passed
    /// with that commit anymore.
    pub(crate) fn record_push_failed(
        &mut self,
        id: TaskId,
        failed: PushFailed,
    ) -> Result<(), Error> {
        let commit = failed.commit.clone();
        self.record_if(id, &[Event::PushFailed(failed)], |task| {
            task.state == TaskState::Passed && task.commit == Some(commit)
        })
    }

    /// Appends an event that does not change the state of the task.
    fn record(&mut self, id: TaskId, event: &Event) -> Result<(), Error> {
        self.record_if(id, std::slice::from_ref(event), |_| true)
    }

    /// Appends events that do not change the state of the task in one transaction, if
    /// `may` allows it for the task as it is then.
    fn record_if(
        &mut self,
        id: TaskId,
        events: &[Event],
        may: impl FnOnce(&Task) -> bool,
    ) -> Result<(), Error> {
        let path = &self.path;
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .in_db(path)?;
        let task = find_task(&tx, id)
            .in_db(path)?
            .ok_or(TaskError::TaskNotFound { id })?;
        if !may(&task) {
            return Ok(());
        }
        for event in events {
            append(&tx, id, event).in_db(path)?;
        }
        tx.commit().in_db(path)?;
        self.recorded.send_replace(());
        Ok(())
    }

    /// The current state of a task.
    ///
    /// # Errors
    ///
    /// Returns [`TaskError::TaskNotFound`] if there is no such task and
    /// [`StoreError::Database`] if SQLite fails.
    pub fn task(&self, id: TaskId) -> Result<Task, Error> {
        find_task(&self.conn, id)
            .in_db(&self.path)?
            .ok_or_else(|| TaskError::TaskNotFound { id }.into())
    }

    /// How a task was created.
    ///
    /// # Errors
    ///
    /// Returns [`TaskError::TaskNotFound`] if there is no such task, and the errors
    /// of [`EventStore::events`].
    pub fn created(&self, id: TaskId) -> Result<TaskCreated, Error> {
        self.events(id)?
            .into_iter()
            .find_map(|recorded| match recorded.event {
                Event::TaskCreated(created) => Some(created),
                _ => None,
            })
            .ok_or_else(|| TaskError::TaskNotFound { id }.into())
    }

    /// Whether a task is queued.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::Database`] if SQLite fails.
    pub fn has_queued(&self) -> Result<bool, Error> {
        Ok(first_queued(&self.conn).in_db(&self.path)?.is_some())
    }

    /// The current state of every task, ordered by ID.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::Database`] if SQLite fails.
    pub fn tasks(&self) -> Result<Vec<Task>, Error> {
        all_tasks(&self.conn).in_db(&self.path)
    }

    /// Every event of a task, oldest first. A task that does not exist has
    /// no events.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::InvalidEvent`] if a stored event cannot be read and
    /// [`StoreError::Database`] if SQLite fails.
    pub fn events(&self, id: TaskId) -> Result<Vec<RecordedEvent>, Error> {
        read_events(&self.conn, &self.path, EVENTS_OF_TASK, [id])
    }

    /// At most `limit` events of the project that come after the event `seq`,
    /// oldest first. Use 0 for `seq` to start at the first event.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::InvalidEvent`] if a stored event cannot be read and
    /// [`StoreError::Database`] if SQLite fails.
    pub fn events_after(&self, seq: u64, limit: usize) -> Result<Vec<RecordedEvent>, Error> {
        read_events(&self.conn, &self.path, EVENTS_AFTER, params![seq, limit])
    }

    /// The sequence number of the last event, or 0 if there is none.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::Database`] if SQLite fails.
    pub fn last_seq(&self) -> Result<u64, Error> {
        last_seq(&self.conn).in_db(&self.path)
    }

    /// The last event and every task as of it, read in one transaction, so
    /// that no event is in the tasks without being counted in the sequence
    /// number.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::InvalidEvent`] if a stored change of a state cannot be read
    /// and [`StoreError::Database`] if SQLite fails.
    pub fn snapshot(&self) -> Result<Snapshot, Error> {
        let path = &self.path;
        let tx = self.conn.unchecked_transaction().in_db(path)?;
        let seq = last_seq(&tx).in_db(path)?;
        let mut changes: BTreeMap<TaskId, Vec<RecordedEvent>> = BTreeMap::new();
        for change in read_events(&tx, path, STATE_CHANGES, [])? {
            changes.entry(change.task).or_default().push(change);
        }
        let with_run = |task: Task| {
            let run = current_run(changes.get(&task.id).map_or(&[], Vec::as_slice));
            (task, run)
        };
        let tasks = all_tasks(&tx).in_db(path)?;
        let tasks = tasks.into_iter().map(with_run).collect();
        Ok(Snapshot { seq, tasks })
    }

    /// The number of tasks in Preparing, Running, or Verifying.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::Database`] if SQLite fails.
    pub fn active_tasks(&self) -> Result<u32, Error> {
        let active = count_active(&self.conn).in_db(&self.path)?;
        Ok(u32::try_from(active).unwrap_or(u32::MAX))
    }

    /// Rebuilds the `tasks` table from the events alone.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::InvalidEvent`] if a stored event cannot be read and
    /// [`StoreError::Database`] if SQLite fails.
    pub fn rebuild(&mut self) -> Result<(), Error> {
        let path = &self.path;
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .in_db(path)?;
        tx.execute("DELETE FROM tasks", []).in_db(path)?;
        for recorded in read_events(&tx, path, ALL_EVENTS, [])? {
            apply_to_tasks(
                &tx,
                recorded.task,
                &recorded.event,
                to_millis(recorded.recorded_at),
            )
            .in_db(path)?;
        }
        tx.commit().in_db(path)?;
        tracing::info!(database = %path.display(), "rebuilt the tasks table");
        Ok(())
    }
}

/// Appends `event` to the events of task `id` and applies it to the `tasks`
/// table.
fn append(conn: &Connection, id: TaskId, event: &Event) -> rusqlite::Result<()> {
    let recorded_at = to_millis(SystemTime::now());
    let (kind, data) =
        encode(event).map_err(|error| rusqlite::Error::ToSqlConversionFailure(error.into()))?;
    conn.execute(
        "INSERT INTO events (task_id, kind, data, recorded_at) VALUES (?1, ?2, ?3, ?4)",
        params![id, kind, data, recorded_at],
    )?;
    apply_to_tasks(conn, id, event, recorded_at)
}

/// Applies one event to the `tasks` table. This is the only place that
/// writes to it, so appending and rebuilding cannot disagree.
fn apply_to_tasks(
    conn: &Connection,
    id: TaskId,
    event: &Event,
    recorded_at: i64,
) -> rusqlite::Result<()> {
    match event {
        Event::TaskCreated(created) => {
            let issue = created.issue.as_ref().map(to_json).transpose()?;
            conn.execute(
                &format!(
                    "INSERT INTO tasks ({TASK_COLUMNS}) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?6, NULL, NULL, ?8, NULL, NULL, ?9, NULL, NULL, NULL, ?10, NULL, NULL)"
                ),
                params![
                    id,
                    created.branch,
                    created.worktree.to_str(),
                    created.state,
                    created.reason,
                    recorded_at,
                    created.prompt,
                    created.interactive,
                    issue,
                    created.title.as_ref().map(TaskTitle::as_str),
                ],
            )?;
        }
        Event::StateChanged(change) => {
            conn.execute(
                "UPDATE tasks SET state = ?2, reason = ?3, state_since = ?4, running_check = NULL, \
                 waiting_check = NULL, previous_state = ?5, \
                 interactive = COALESCE(?6, interactive), push_failed = NULL, \
                 note = CASE WHEN ?7 THEN NULL ELSE note END WHERE id = ?1",
                params![
                    id,
                    change.to,
                    change.reason,
                    recorded_at,
                    change.previous_state(),
                    change.interactive(),
                    change.decision.is_some(),
                ],
            )?;
        }
        Event::NoteLeft(note) => {
            conn.execute(
                "UPDATE tasks SET note = ?2 WHERE id = ?1",
                params![id, note.first_line()],
            )?;
        }
        Event::CheckStarted(started) => set_check(conn, id, Some(started), None)?,
        Event::CheckWaiting(waiting) => set_check(conn, id, None, Some(waiting))?,
        Event::CheckResult(_) => set_check(conn, id, None, None)?,
        Event::CommitRecorded(recorded) => {
            conn.execute(
                "UPDATE tasks SET commit_hash = ?2 WHERE id = ?1",
                params![id, recorded.commit],
            )?;
        }
        Event::DiffSummaryRecorded(summary) => {
            if summary.files.is_empty() {
                conn.execute(
                    "UPDATE tasks SET commit_hash = NULL WHERE id = ?1",
                    params![id],
                )?;
            }
        }
        Event::PullRequestRecorded(pull_request) => {
            let pull_request = to_json(pull_request)?;
            conn.execute(
                "UPDATE tasks SET pull_request = ?2, pull_request_status = NULL, \
                 pull_request_unreachable = NULL, push_failed = NULL WHERE id = ?1",
                params![id, pull_request],
            )?;
        }
        Event::PullRequestObserved(status) => {
            let status = to_json(status)?;
            conn.execute(
                "UPDATE tasks SET pull_request_status = ?2, pull_request_unreachable = NULL \
                 WHERE id = ?1",
                params![id, status],
            )?;
        }
        Event::PullRequestUnreachable(unreachable) => {
            set_column(conn, id, "pull_request_unreachable", unreachable)?;
        }
        Event::PushFailed(failed) => {
            set_column(conn, id, "push_failed", failed)?;
        }
        Event::ProcessGroupStarted(_)
        | Event::WorktreeCreated(_)
        | Event::WorktreePrepared(_)
        | Event::RefsChanged(_)
        | Event::AgentPrompted(_)
        | Event::ChecksPlanned(_)
        | Event::SignalsFound(_)
        | Event::RiskJudged(_)
        | Event::IssueOpened(_)
        | Event::ConfigRecorded(_) => {}
    }
    Ok(())
}

/// Says which check of task `id` runs or waits now, if one does.
fn set_check(
    conn: &Connection,
    id: TaskId,
    running: Option<&CheckStarted>,
    waiting: Option<&CheckWaiting>,
) -> rusqlite::Result<()> {
    conn.execute(
        "UPDATE tasks SET running_check = ?2, waiting_check = ?3 WHERE id = ?1",
        params![
            id,
            running.map(to_json).transpose()?,
            waiting.map(to_json).transpose()?,
        ],
    )?;
    Ok(())
}

/// Puts `value` as JSON into `column` of task `id`.
fn set_column(
    conn: &Connection,
    id: TaskId,
    column: &str,
    value: &impl serde::Serialize,
) -> rusqlite::Result<()> {
    conn.execute(
        &format!("UPDATE tasks SET {column} = ?2 WHERE id = ?1"),
        params![id, to_json(value)?],
    )?;
    Ok(())
}

/// `value` as the text of a column.
fn to_json(value: &impl serde::Serialize) -> rusqlite::Result<String> {
    serde_json::to_string(value)
        .map_err(|error| rusqlite::Error::ToSqlConversionFailure(error.into()))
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
    let data: Value = serde_json::from_str(data)?;
    serde_json::from_value(serde_json::json!({ "kind": kind, "data": data }))
}

/// Reads the events that the query `sql` selects with `params`, in the order
/// the query gives them, which is the order of their sequence numbers.
fn read_events(
    conn: &Connection,
    path: &Path,
    sql: &str,
    params: impl Params,
) -> Result<Vec<RecordedEvent>, Error> {
    let mut statement = conn.prepare(sql).in_db(path)?;
    let rows = statement
        .query_map(params, |row| {
            Ok((
                row.get::<_, u64>(0)?,
                row.get::<_, TaskId>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, i64>(4)?,
            ))
        })
        .in_db(path)?;
    let mut events = Vec::new();
    for row in rows {
        let (seq, task, kind, data, recorded_at) = row.in_db(path)?;
        let event = decode(&kind, &data).map_err(|source| StoreError::InvalidEvent {
            path: path.to_path_buf(),
            seq,
            source,
        })?;
        events.push(RecordedEvent {
            seq,
            task,
            recorded_at: from_millis(recorded_at),
            event,
        });
    }
    Ok(events)
}

/// Fails if a task that has not been closed uses `branch` or `worktree`.
fn ensure_not_in_use(
    conn: &Connection,
    path: &Path,
    branch: &str,
    worktree: &Path,
) -> Result<(), Error> {
    if let Some(task) = active_task(conn, "branch", branch).in_db(path)? {
        return Err(WorktreeError::BranchInUse {
            branch: branch.to_owned(),
            task: task.id,
        }
        .into());
    }
    if let Some(worktree) = worktree.to_str()
        && let Some(task) = active_task(conn, "worktree", worktree).in_db(path)?
    {
        return Err(WorktreeError::WorktreeInUse {
            worktree: task.worktree,
            task: task.id,
        }
        .into());
    }
    Ok(())
}

/// The task that has not been closed and has `value` in `column`.
fn active_task(conn: &Connection, column: &str, value: &str) -> rusqlite::Result<Option<Task>> {
    conn.query_row(
        &format!(
            "SELECT {TASK_COLUMNS} FROM tasks \
             WHERE {column} = ?1 AND state NOT IN ('cleaned', 'dropped', 'merged')"
        ),
        [value],
        task_from_row,
    )
    .optional()
}

/// The number of tasks that are Preparing, Running, or Verifying.
fn count_active(conn: &Connection) -> rusqlite::Result<usize> {
    conn.query_row(
        "SELECT COUNT(*) FROM tasks WHERE state IN ('preparing', 'running', 'verifying')",
        [],
        |row| row.get(0),
    )
}

/// Whether fewer than `limit` tasks are Preparing, Running, or Verifying.
fn has_free_slot(conn: &Connection, limit: NonZeroUsize) -> rusqlite::Result<bool> {
    Ok(count_active(conn)? < limit.get())
}

fn last_seq(conn: &Connection) -> rusqlite::Result<u64> {
    conn.query_row("SELECT COALESCE(MAX(seq), 0) FROM events", [], |row| {
        row.get(0)
    })
}

fn all_tasks(conn: &Connection) -> rusqlite::Result<Vec<Task>> {
    conn.prepare(&format!("SELECT {TASK_COLUMNS} FROM tasks ORDER BY id"))
        .and_then(|mut statement| statement.query_map([], task_from_row)?.collect())
}

/// Whether a task that is requested now may start: a slot is free and no task has
/// waited longer.
fn may_start(conn: &Connection, limit: NonZeroUsize) -> rusqlite::Result<bool> {
    Ok(has_free_slot(conn, limit)? && first_queued(conn)?.is_none())
}

/// The queued task that has waited longest. Nothing is recorded for a task while
/// it is queued, so its last event is the one that queued it. The ID does not tell
/// the order, because a retry queues an old task.
fn first_queued(conn: &Connection) -> rusqlite::Result<Option<Task>> {
    conn.query_row(
        &format!(
            "SELECT {TASK_COLUMNS} FROM tasks WHERE state = 'queued' \
             ORDER BY (SELECT MAX(seq) FROM events WHERE task_id = tasks.id) LIMIT 1"
        ),
        [],
        task_from_row,
    )
    .optional()
}

/// Reads back a task written earlier in the same transaction.
fn written_task(conn: &Connection, path: &Path, id: TaskId) -> Result<Task, Error> {
    Ok(find_task(conn, id)
        .in_db(path)?
        .expect("the task was written in this transaction"))
}

fn find_task(conn: &Connection, id: TaskId) -> rusqlite::Result<Option<Task>> {
    conn.query_row(
        &format!("SELECT {TASK_COLUMNS} FROM tasks WHERE id = ?1"),
        [id],
        task_from_row,
    )
    .optional()
}

fn task_from_row(row: &Row<'_>) -> rusqlite::Result<Task> {
    Ok(Task {
        id: row.get(0)?,
        branch: row.get(1)?,
        worktree: PathBuf::from(row.get::<_, String>(2)?),
        state: row.get::<_, TaskState>(3)?,
        reason: row.get(4)?,
        created_at: from_millis(row.get(5)?),
        prompt: row.get(6)?,
        state_since: from_millis(row.get(7)?),
        running_check: json_from_row(row, 8)?,
        previous_state: row.get(9)?,
        interactive: row.get(10)?,
        commit: row.get(11)?,
        pull_request: json_from_row(row, 12)?,
        issue: json_from_row(row, 13)?,
        pull_request_status: json_from_row(row, 14)?,
        pull_request_unreachable: json_from_row(row, 15)?,
        push_failed: json_from_row(row, 16)?,
        given_title: title_from_row(row, 17)?,
        note: row.get(18)?,
        waiting_check: json_from_row(row, 19)?,
    })
}

fn title_from_row(row: &Row<'_>, column: usize) -> rusqlite::Result<Option<TaskTitle>> {
    row.get::<_, Option<String>>(column)?
        .map(TaskTitle::try_from)
        .transpose()
        .map_err(|error| {
            rusqlite::Error::FromSqlConversionFailure(column, Type::Text, error.into())
        })
}

fn json_from_row<T: DeserializeOwned>(row: &Row<'_>, column: usize) -> rusqlite::Result<Option<T>> {
    row.get::<_, Option<String>>(column)?
        .map(|text| serde_json::from_str(&text))
        .transpose()
        .map_err(|error| {
            rusqlite::Error::FromSqlConversionFailure(column, Type::Text, error.into())
        })
}

trait InDatabase<T> {
    /// Attaches the database path to a SQLite error.
    fn in_db(self, path: &Path) -> Result<T, Error>;
}

impl<T> InDatabase<T> for rusqlite::Result<T> {
    fn in_db(self, path: &Path) -> Result<T, Error> {
        self.map_err(|source| {
            StoreError::Database {
                path: path.to_path_buf(),
                source,
            }
            .into()
        })
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;
    use std::path::{Path, PathBuf};
    use std::time::Duration;

    use nook_test_support::TempHome;
    use rusqlite::Connection;
    use tokio::sync::watch;

    use super::{EVENTS_OF_TASK, EventStore, MIGRATIONS, StoreError, active_task};
    use crate::Error;
    use crate::config::OnFail;
    use crate::event::{
        AgentNote, AgentPrompted, CheckOutcome, CheckResult, CheckStarted, CheckWaiting,
        ChecksPlanned, CommitRecorded, CopiedFile, Decider, Decision, DiffSummary, Event,
        FileChange, OtherTask, PlannedCheck, PullRequest, RefChange, RefsChanged, SharedLink,
        Signal, SignalKind, SignalsFound, StateChanged, Subject, TaskCreated, Verdict,
        WorktreePrepared, from_millis,
    };
    use crate::issue::Issue;
    use crate::paths::NookDir;
    use crate::project::ProjectName;
    use crate::pull_request::{Readiness, Rules};
    use crate::subscription::TaskOverview;
    use crate::task::{TaskError, TaskId, TaskState};
    use crate::worktree::WorktreeError;

    struct Fixture {
        _temp: TempHome,
        nook: NookDir,
        project: ProjectName,
    }

    impl Fixture {
        fn new() -> Self {
            let temp = TempHome::new();
            let nook = NookDir::new(temp.nook_dir());
            Self {
                _temp: temp,
                nook,
                project: "app".parse().unwrap(),
            }
        }

        fn open(&self) -> EventStore {
            EventStore::open(&self.nook, &self.project).unwrap()
        }
    }

    fn created(branch: &str) -> TaskCreated {
        TaskCreated {
            branch: branch.to_owned(),
            worktree: PathBuf::from("/n/worktrees/app").join(branch.replace('/', "-")),
            state: TaskState::Preparing,
            reason: "started".to_owned(),
            prompt: None,
            agent: None,
            scope: Vec::new(),
            interactive: false,
            issue: None,
            title: None,
        }
    }

    fn change(from: TaskState, to: TaskState, reason: &str) -> StateChanged {
        StateChanged {
            from,
            to,
            reason: reason.to_owned(),
            decision: None,
            retry: None,
            interrupted: false,
            back_from: None,
            more_time: Vec::new(),
        }
    }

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
        assert!(matches!(error, Error::NonUtf8Path { .. }), "{error:?}");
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
        assert!(
            matches!(
                error,
                Error::Task(TaskError::TaskStateMismatch {
                    expected: TaskState::Running,
                    actual: TaskState::Preparing,
                    ..
                })
            ),
            "{error:?}"
        );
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
            Err(Error::Task(TaskError::TaskNotFound { .. }))
        ));
        assert!(matches!(
            store.record_check(missing, check("test", CheckOutcome::Passed)),
            Err(Error::Task(TaskError::TaskNotFound { .. }))
        ));
        assert!(matches!(
            store.task(missing),
            Err(Error::Task(TaskError::TaskNotFound { .. }))
        ));
        assert_eq!(store.events(missing).unwrap(), []);
    }

    #[test]
    fn active_branch_and_worktree_cannot_be_reused() {
        let fixture = Fixture::new();
        let mut store = fixture.open();
        let first = store.create_task(|_| created("nook/x")).unwrap();

        let error = store.create_task(|_| created("nook/x")).unwrap_err();
        assert!(
            matches!(error, Error::Worktree(WorktreeError::BranchInUse { .. })),
            "{error:?}"
        );
        let mut same_dir = created("nook-x");
        same_dir.worktree = first.worktree.clone();
        let error = store.create_task(|_| same_dir.clone()).unwrap_err();
        assert!(
            matches!(error, Error::Worktree(WorktreeError::WorktreeInUse { .. })),
            "{error:?}"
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
        assert_eq!(active_task(&store.conn, "branch", "nook/x").unwrap(), None);
        let second = store.create_task(|_| created("nook/x")).unwrap();
        assert_eq!(second.id.get(), 2);
        assert_eq!(second.worktree, first.worktree);
        assert_eq!(
            active_task(&store.conn, "branch", "nook/x").unwrap(),
            Some(second.clone())
        );
        assert_eq!(
            active_task(&store.conn, "worktree", first.worktree.to_str().unwrap()).unwrap(),
            Some(second.clone())
        );

        // The cleaned task cannot become active while the branch is taken.
        let error = store
            .change_state(
                first.id,
                change(TaskState::Cleaned, TaskState::Queued, "retried"),
            )
            .unwrap_err();
        assert!(
            matches!(error, Error::Worktree(WorktreeError::BranchInUse { .. })),
            "{error:?}"
        );

        // Replaying in order rebuilds both tasks despite the shared branch.
        let before = store.tasks().unwrap();
        store.rebuild().unwrap();
        assert_eq!(store.tasks().unwrap(), before);
    }

    #[test]
    fn unknown_event_kind_is_reported_as_invalid() {
        let fixture = Fixture::new();
        let mut store = fixture.open();
        let id = store.create_task(|_| created("nook/1")).unwrap().id;
        store
            .conn
            .execute(
                "INSERT INTO events (task_id, kind, data, recorded_at) \
                 VALUES (1, 'future_thing', '{}', 0)",
                [],
            )
            .unwrap();
        for error in [store.events(id).unwrap_err(), store.rebuild().unwrap_err()] {
            assert!(
                matches!(error, Error::Store(StoreError::InvalidEvent { seq: 2, .. })),
                "{error:?}"
            );
        }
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
                    added: Some(10),
                    deleted: Some(2),
                },
                FileChange {
                    path: "logo.png".to_owned(),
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
        };
        store.record_prepared(id, prepared).unwrap();
        let changed = RefsChanged {
            changes: vec![RefChange {
                name: "refs/heads/main".to_owned(),
                old: Some("ba5e".to_owned()),
                new: None,
            }],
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
    fn signals_are_stored_with_stable_names() {
        let fixture = Fixture::new();
        let mut store = fixture.open();
        let id = store.create_task(|_| created("nook/1")).unwrap().id;
        let signal = |subject| Signal {
            kind: SignalKind::NothingChanged,
            subject,
            detail: "look".to_owned(),
        };
        let file = |line| Subject::File {
            path: "a.rs".to_owned(),
            line,
        };
        let found = SignalsFound {
            signals: vec![
                signal(None),
                signal(Some(file(None))),
                signal(Some(file(Some(7)))),
                signal(Some(Subject::Check {
                    name: "test".to_owned(),
                })),
                signal(Some(Subject::Ref {
                    name: "refs/heads/main".to_owned(),
                    old: Some("ba5e".to_owned()),
                    new: None,
                })),
                signal(Some(Subject::Note { run: 2 })),
            ],
        };
        store.record_signals(id, found).unwrap();
        let (kind, data): (String, String) = store
            .conn
            .query_row("SELECT kind, data FROM events WHERE seq = 2", [], |row| {
                Ok((row.get(0)?, row.get(1)?))
            })
            .unwrap();
        assert_eq!(kind, "signals_found");
        let signal = |subject: serde_json::Value| {
            serde_json::json!({
                "kind": "nothing_changed",
                "subject": subject,
                "detail": "look",
            })
        };
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&data).unwrap(),
            serde_json::json!({ "signals": [
                { "kind": "nothing_changed", "detail": "look" },
                signal(serde_json::json!({ "type": "file", "path": "a.rs" })),
                signal(serde_json::json!({ "type": "file", "path": "a.rs", "line": 7 })),
                signal(serde_json::json!({ "type": "check", "name": "test" })),
                signal(serde_json::json!({
                    "type": "ref", "name": "refs/heads/main", "old": "ba5e", "new": null,
                })),
                signal(serde_json::json!({ "type": "note", "run": 2 })),
            ] })
        );
    }

    #[test]
    fn a_decision_is_stored_with_stable_names_and_older_changes_have_none() {
        let fixture = Fixture::new();
        let mut store = fixture.open();
        let id = store.create_task(|_| created("nook/1")).unwrap().id;
        let decided = |from, to, verdict| StateChanged {
            decision: Some(Decision {
                by: Decider::User,
                commit: "c0ffee".to_owned(),
                verdict,
            }),
            ..change(from, to, "decided")
        };
        let approved = Verdict::Approved { reason: None };
        let change_approved = decided(TaskState::Preparing, TaskState::Passed, approved);
        store.change_state(id, change_approved).unwrap();
        let rejected = Verdict::Rejected {
            reason: "no".to_owned(),
        };
        let change_rejected = decided(TaskState::Passed, TaskState::Failed, rejected);
        store.change_state(id, change_rejected).unwrap();
        let old = r#"{"from":"failed","to":"cleaned","reason":"old"}"#;
        store
            .conn
            .execute(
                "INSERT INTO events (task_id, kind, data, recorded_at)
                 VALUES (?1, 'state_changed', ?2, 0)",
                rusqlite::params![id, old],
            )
            .unwrap();

        let rows: Vec<(String, String)> = store
            .conn
            .prepare("SELECT kind, data FROM events WHERE seq > 1 ORDER BY seq")
            .unwrap()
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        let data =
            |index: usize| -> serde_json::Value { serde_json::from_str(&rows[index].1).unwrap() };
        assert!(rows.iter().all(|row| row.0 == "state_changed"));
        assert_eq!(
            data(0),
            serde_json::json!({
                "from": "preparing",
                "to": "passed",
                "reason": "decided",
                "decision": {
                    "by": "user",
                    "commit": "c0ffee",
                    "verdict": "approved",
                    "reason": null,
                },
            })
        );
        assert_eq!(
            data(1)["decision"],
            serde_json::json!({
                "by": "user",
                "commit": "c0ffee",
                "verdict": "rejected",
                "reason": "no",
            })
        );
        let events = store.events(id).unwrap();
        let Some(Event::StateChanged(last)) = events.last().map(|recorded| &recorded.event) else {
            panic!("the last event is not a state change: {events:?}");
        };
        assert_eq!(last.decision, None);
    }

    #[test]
    fn a_check_result_of_an_older_nook_is_read() {
        let fixture = Fixture::new();
        let mut store = fixture.open();
        let id = store.create_task(|_| created("nook/1")).unwrap().id;
        let data = serde_json::json!({
            "name": "test",
            "outcome": "passed",
            "exit_code": 0,
            "duration_ms": 1234,
            "commit": "c0ffee",
            "base_commit": "ba5e",
            "env_hash": "e1",
        });
        store
            .conn
            .execute(
                "INSERT INTO events (task_id, kind, data, recorded_at)
                 VALUES (?1, 'check_result', ?2, 0)",
                (1, data.to_string()),
            )
            .unwrap();

        let events = store.events(id).unwrap();

        let Event::CheckResult(result) = &events[1].event else {
            panic!("expected a check result, got {:?}", events[1].event);
        };
        assert_eq!(result.config_commit, "ba5e");
        assert_eq!(result.on_fail, OnFail::Fail);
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
    fn tasks_are_rebuilt_from_events_alone() {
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

        store.conn.execute("DELETE FROM tasks", []).unwrap();
        assert_eq!(store.tasks().unwrap(), []);
        store.rebuild().unwrap();
        assert_eq!(store.tasks().unwrap(), before);

        store
            .conn
            .execute("UPDATE tasks SET state = 'running', reason = 'wrong'", [])
            .unwrap();
        store.rebuild().unwrap();
        assert_eq!(store.tasks().unwrap(), before);
    }

    #[test]
    fn a_database_at_the_previous_schema_version_gets_the_prompt_and_the_state_start() {
        let fixture = Fixture::new();
        std::fs::create_dir_all(fixture.nook.project_dir(&fixture.project)).unwrap();
        let old = Connection::open(fixture.nook.database(&fixture.project)).unwrap();
        for migration in &MIGRATIONS[..4] {
            old.execute_batch(migration).unwrap();
        }
        old.pragma_update(None, "user_version", 4).unwrap();
        let insert_event = |task: u64, kind: &str, data: &str, recorded_at: i64| {
            old.execute(
                "INSERT INTO events (task_id, kind, data, recorded_at) VALUES (?1, ?2, ?3, ?4)",
                rusqlite::params![task, kind, data, recorded_at],
            )
            .unwrap();
        };
        let created = |id: u64, state: &str, prompt: &str| {
            format!(
                r#"{{"branch":"b{id}","worktree":"/w{id}","state":"{state}","reason":"r"{prompt}}}"#
            )
        };
        insert_event(
            1,
            "task_created",
            &created(1, "preparing", r#","prompt":"do it""#),
            1000,
        );
        insert_event(
            1,
            "commit_recorded",
            r#"{"commit":"c0ffee","created":true}"#,
            1500,
        );
        insert_event(
            1,
            "state_changed",
            r#"{"from":"preparing","to":"running","reason":"ready"}"#,
            2000,
        );
        insert_event(2, "task_created", &created(2, "queued", ""), 3000);
        for (id, state, reason, created_at) in
            [(1, "running", "ready", 1000), (2, "queued", "r", 3000)]
        {
            old.execute(
                "INSERT INTO tasks (id, branch, worktree, state, reason, created_at) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                rusqlite::params![
                    id,
                    format!("b{id}"),
                    format!("/w{id}"),
                    state,
                    reason,
                    created_at
                ],
            )
            .unwrap();
        }
        drop(old);

        let mut store = fixture.open();

        let tasks = store.tasks().unwrap();
        assert_eq!(tasks[0].prompt.as_deref(), Some("do it"));
        assert_eq!(tasks[0].state_since, from_millis(2000));
        assert_eq!(tasks[0].running_check, None);
        assert_eq!(tasks[1].prompt, None);
        assert_eq!(tasks[1].state_since, from_millis(3000));
        // The migrated rows are what replaying the events gives.
        store.rebuild().unwrap();
        let rebuilt = store.tasks().unwrap();
        assert_eq!(rebuilt[0].prompt, tasks[0].prompt);
        assert_eq!(rebuilt[0].state_since, tasks[0].state_since);
        assert_eq!(rebuilt[1].state_since, tasks[1].state_since);
    }

    /// The task changed nothing and passed, which it would not do today.
    #[test]
    fn a_database_from_before_needs_review_keeps_its_tasks_and_events() {
        let fixture = Fixture::new();
        std::fs::create_dir_all(fixture.nook.project_dir(&fixture.project)).unwrap();
        let path = fixture.nook.database(&fixture.project);
        let old = Connection::open(&path).unwrap();
        for migration in &MIGRATIONS[..7] {
            old.execute_batch(migration).unwrap();
        }
        old.pragma_update(None, "user_version", 7).unwrap();
        old.execute_batch(
            r#"
INSERT INTO events (task_id, kind, data, recorded_at) VALUES
(1, 'task_created', '{"branch":"b1","worktree":"/w1","state":"preparing","reason":"r","prompt":"do it"}', 1000),
(1, 'state_changed', '{"from":"preparing","to":"running","reason":"ready"}', 2000),
(1, 'state_changed', '{"from":"running","to":"verifying","reason":"exited"}', 3000),
(1, 'diff_summary_recorded', '{"base_commit":"ba5e","files":[]}', 4000),
(1, 'state_changed', '{"from":"verifying","to":"passed","reason":"every check passed"}', 5000),
(2, 'task_created', '{"branch":"b2","worktree":"/w2","state":"queued","reason":"full"}', 6000);
INSERT INTO tasks VALUES
(1, 'b1', '/w1', 'passed', 'every check passed', 1000, 'do it', 5000, NULL),
(2, 'b2', '/w2', 'queued', 'full', 6000, NULL, 6000, NULL);
"#,
        )
        .unwrap();
        let rows = |conn: &Connection| -> Vec<Vec<rusqlite::types::Value>> {
            // The columns that the old database has.
            [
                "SELECT * FROM events ORDER BY seq",
                "SELECT id, branch, worktree, state, reason, created_at, prompt, state_since, \
                 running_check FROM tasks ORDER BY id",
            ]
            .into_iter()
            .flat_map(|query| {
                let mut statement = conn.prepare(query).unwrap();
                let columns = statement.column_count();
                let rows = statement
                    .query_map([], |row| (0..columns).map(|index| row.get(index)).collect())
                    .unwrap();
                rows.collect::<Result<Vec<_>, _>>().unwrap()
            })
            .collect()
        };
        let before = rows(&old);
        drop(old);

        let mut store = fixture.open();

        assert_eq!(rows(&store.conn), before);
        let tasks = store.tasks().unwrap();
        let states: Vec<TaskState> = tasks.iter().map(|task| task.state).collect();
        assert_eq!(states, [TaskState::Passed, TaskState::Queued]);
        assert_eq!(store.events(tasks[0].id).unwrap().len(), 5);
        store.rebuild().unwrap();
        assert_eq!(store.tasks().unwrap(), tasks);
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
    fn tasks_that_were_cleaned_before_tasks_could_be_dropped_are_still_closed() {
        let fixture = Fixture::new();
        std::fs::create_dir_all(fixture.nook.project_dir(&fixture.project)).unwrap();
        let old = Connection::open(fixture.nook.database(&fixture.project)).unwrap();
        let before = 22;
        for migration in &MIGRATIONS[..before] {
            old.execute_batch(migration).unwrap();
        }
        old.pragma_update(None, "user_version", before).unwrap();
        old.execute_batch(
            r#"
INSERT INTO events (task_id, kind, data, recorded_at) VALUES
(1, 'task_created', '{"branch":"b","worktree":"/n/worktrees/app/b","state":"queued","reason":"r"}', 1000),
(1, 'state_changed', '{"from":"queued","to":"cleaned","reason":"cleaned by the user"}', 2000),
(2, 'task_created', '{"branch":"b","worktree":"/n/worktrees/app/b","state":"queued","reason":"r"}', 3000);
INSERT INTO tasks (id, branch, worktree, state, reason, created_at, state_since) VALUES
(1, 'b', '/n/worktrees/app/b', 'cleaned', 'cleaned by the user', 1000, 2000),
(2, 'b', '/n/worktrees/app/b', 'queued', 'r', 3000, 3000);
"#,
        )
        .unwrap();
        drop(old);

        let mut store = fixture.open();

        let closed = |store: &EventStore| -> Vec<(u64, String)> {
            let tasks = store.tasks().unwrap().into_iter();
            tasks
                .filter(|task| task.state.is_closed())
                .map(|task| (task.id.get(), task.reason))
                .collect()
        };
        let expected = [(1, "cleaned by the user".to_owned())];
        assert_eq!(closed(&store), expected);
        store.rebuild().unwrap();
        assert_eq!(closed(&store), expected);
        // A dropped task frees its branch, as a cleaned one does.
        let dropped = change(TaskState::Queued, TaskState::Dropped, "no");
        store
            .change_state(TaskId::new(2).unwrap(), dropped)
            .unwrap();
        store.create_task(|_| created("b")).unwrap();
    }

    #[test]
    fn an_older_database_gets_the_previous_state_and_whether_the_user_talks_to_the_agent() {
        let fixture = Fixture::new();
        std::fs::create_dir_all(fixture.nook.project_dir(&fixture.project)).unwrap();
        let old = Connection::open(fixture.nook.database(&fixture.project)).unwrap();
        let before = 8;
        for migration in &MIGRATIONS[..before] {
            old.execute_batch(migration).unwrap();
        }
        old.pragma_update(None, "user_version", before).unwrap();
        let insert_event = |task: u64, kind: &str, data: &str| {
            old.execute(
                "INSERT INTO events (task_id, kind, data, recorded_at) VALUES (?1, ?2, ?3, 1000)",
                rusqlite::params![task, kind, data],
            )
            .unwrap();
        };
        let created = |id: u64| {
            format!(r#"{{"branch":"b{id}","worktree":"/w{id}","state":"preparing","reason":"r"}}"#)
        };
        let moved =
            |from: &str, to: &str| format!(r#"{{"from":"{from}","to":"{to}","reason":"r"}}"#);
        insert_event(1, "task_created", &created(1));
        insert_event(1, "state_changed", &moved("preparing", "running"));
        insert_event(1, "state_changed", &moved("running", "verifying"));
        insert_event(1, "state_changed", &moved("verifying", "error"));
        let interactive = created(2).replace('}', r#","interactive":true}"#);
        insert_event(2, "task_created", &interactive);
        for (id, state) in [(1, "error"), (2, "preparing")] {
            old.execute(
                "INSERT INTO tasks (id, branch, worktree, state, reason, created_at) \
                 VALUES (?1, ?2, ?3, ?4, 'r', 1000)",
                rusqlite::params![id, format!("b{id}"), format!("/w{id}"), state],
            )
            .unwrap();
        }
        drop(old);

        let mut store = fixture.open();

        let tasks = store.tasks().unwrap();
        assert_eq!(tasks[0].previous_state, Some(TaskState::Verifying));
        assert_eq!(tasks[1].previous_state, None);
        assert_eq!([tasks[0].interactive, tasks[1].interactive], [false, true]);
        store.rebuild().unwrap();
        let rebuilt = store.tasks().unwrap();
        assert_eq!(rebuilt[0].previous_state, tasks[0].previous_state);
        assert_eq!(rebuilt[1].previous_state, tasks[1].previous_state);
        assert_eq!(
            [rebuilt[0].interactive, rebuilt[1].interactive],
            [false, true]
        );
    }

    #[test]
    fn a_database_before_pull_requests_were_followed_can_close_a_merged_task() {
        let fixture = Fixture::new();
        std::fs::create_dir_all(fixture.nook.project_dir(&fixture.project)).unwrap();
        let old = Connection::open(fixture.nook.database(&fixture.project)).unwrap();
        let before = MIGRATIONS
            .iter()
            .position(|migration| migration.contains("pull_request_status"))
            .unwrap();
        for migration in &MIGRATIONS[..before] {
            old.execute_batch(migration).unwrap();
        }
        old.pragma_update(None, "user_version", before).unwrap();
        old.execute_batch(
            r#"
INSERT INTO events (task_id, kind, data, recorded_at) VALUES
(1, 'task_created', '{"branch":"b","worktree":"/w","state":"queued","reason":"r"}', 1000),
(1, 'state_changed', '{"from":"verifying","to":"passed","reason":"r"}', 2000),
(1, 'pull_request_recorded', '{"number":40,"url":"u","title":"t","commit":"c0ffee"}', 3000);
INSERT INTO tasks (id, branch, worktree, state, reason, created_at, state_since, pull_request)
VALUES (1, 'b', '/w', 'passed', 'r', 1000, 2000,
    '{"number":40,"url":"u","title":"t","commit":"c0ffee"}');
"#,
        )
        .unwrap();
        drop(old);

        let mut store = fixture.open();

        let id = TaskId::new(1).unwrap();
        let task = store.task(id).unwrap();
        assert_eq!(task.pull_request.unwrap().number, 40);
        assert_eq!(task.pull_request_status, None);
        assert_eq!(task.pull_request_unreachable, None);
        let merged = change(TaskState::Passed, TaskState::Merged, "PR #40");
        store.change_state(id, merged).unwrap();
        // A merged task frees its branch, as a dropped one does.
        store.create_task(|_| created("b")).unwrap();
        store.rebuild().unwrap();
        assert_eq!(store.task(id).unwrap().state, TaskState::Merged);
    }

    /// A status of a pull request from before Nook asked whether it is a draft, whether a
    /// rule stops it, and whether its checks are registered. It waits for the next answer.
    #[test]
    fn a_status_from_before_drafts_and_rules_waits_for_github() {
        let fixture = Fixture::new();
        std::fs::create_dir_all(fixture.nook.project_dir(&fixture.project)).unwrap();
        let old = Connection::open(fixture.nook.database(&fixture.project)).unwrap();
        for migration in MIGRATIONS {
            old.execute_batch(migration).unwrap();
        }
        old.pragma_update(None, "user_version", MIGRATIONS.len())
            .unwrap();
        let status = r#"{"state":"open","commit":"c0ffee","base":"main","base_commit":null,
            "mergeability":{"state":"clean"},"checks":[],"reviews":[],"comments":[],
            "has_more":false}"#;
        let pull_request = r#"{"number":40,"url":"u","title":"t","commit":"c0ffee"}"#;
        old.execute_batch(&format!(
            r#"
INSERT INTO events (task_id, kind, data, recorded_at) VALUES
(1, 'task_created', '{{"branch":"b","worktree":"/w","state":"queued","reason":"r"}}', 1000),
(1, 'state_changed', '{{"from":"verifying","to":"passed","reason":"r"}}', 2000),
(1, 'pull_request_recorded', '{pull_request}', 3000),
(1, 'pull_request_observed', '{status}', 4000);
INSERT INTO tasks (id, branch, worktree, state, reason, created_at, state_since, pull_request,
    pull_request_status)
VALUES (1, 'b', '/w', 'passed', 'r', 1000, 2000, '{pull_request}', '{status}');
"#
        ))
        .unwrap();
        drop(old);

        let mut store = fixture.open();
        let id = TaskId::new(1).unwrap();
        for _ in 0..2 {
            let status = store.task(id).unwrap().pull_request_status.unwrap();
            assert_eq!(
                (status.is_draft, status.rules, status.checks_registered),
                (false, Rules::Unknown, false)
            );
            let overview = TaskOverview::new(store.task(id).unwrap(), 1);
            let Readiness::Open(open) = overview.pull_request_readiness() else {
                panic!("the pull request should be open");
            };
            assert_eq!(open.to_string(), "▸ waits for GitHub");
            store.rebuild().unwrap();
        }
    }

    /// What tells whether a pull request can be opened, for a task with a commit, one
    /// that changed nothing after all, and one without a commit.
    #[test]
    fn a_database_before_pull_requests_gets_the_commit_from_the_last_diff() {
        let fixture = Fixture::new();
        std::fs::create_dir_all(fixture.nook.project_dir(&fixture.project)).unwrap();
        let old = Connection::open(fixture.nook.database(&fixture.project)).unwrap();
        let before = MIGRATIONS
            .iter()
            .position(|migration| migration.contains("commit_hash"))
            .unwrap();
        for migration in &MIGRATIONS[..before] {
            old.execute_batch(migration).unwrap();
        }
        old.pragma_update(None, "user_version", before).unwrap();
        let commit = |hash: &str| format!(r#"{{"commit":"{hash}","created":true}}"#);
        let file = r#"{"path":"a","added":1,"deleted":0}"#;
        let diff = |files: &str| format!(r#"{{"base_commit":"ba5e","files":[{files}]}}"#);
        for (id, events) in [
            (
                1,
                vec![
                    ("commit_recorded", commit("c1")),
                    ("diff_summary_recorded", diff(file)),
                ],
            ),
            (
                2,
                vec![
                    ("commit_recorded", commit("c1")),
                    ("diff_summary_recorded", diff(file)),
                    ("commit_recorded", commit("c2")),
                    ("diff_summary_recorded", diff("")),
                ],
            ),
            (3, vec![]),
        ] {
            let created = format!(
                r#"{{"branch":"b{id}","worktree":"/w{id}","state":"preparing","reason":"r"}}"#
            );
            for (kind, data) in std::iter::once(("task_created", created)).chain(events) {
                old.execute(
                    "INSERT INTO events (task_id, kind, data, recorded_at) \
                     VALUES (?1, ?2, ?3, 1000)",
                    rusqlite::params![id, kind, data],
                )
                .unwrap();
            }
            old.execute(
                "INSERT INTO tasks (id, branch, worktree, state, reason, created_at, state_since) \
                 VALUES (?1, ?2, ?3, 'preparing', 'r', 1000, 1000)",
                rusqlite::params![id, format!("b{id}"), format!("/w{id}")],
            )
            .unwrap();
        }
        drop(old);

        let mut store = fixture.open();

        let tasks = store.tasks().unwrap();
        let commits: Vec<_> = tasks.iter().map(|task| task.commit.as_deref()).collect();
        assert_eq!(commits, [Some("c1"), None, None]);
        store.rebuild().unwrap();
        assert_eq!(store.tasks().unwrap(), tasks);
    }

    #[test]
    fn the_issue_of_a_task_is_kept_and_rebuilt() {
        let fixture = Fixture::new();
        let mut store = fixture.open();
        let issue = Issue {
            number: 52,
            url: "https://github.com/yournook/app/issues/52".to_owned(),
            title: "Fix \"it\"".to_owned(),
            body: "Now.\n\nAll.".to_owned(),
        };
        let from_issue = created("nook/1").with_issue(Some(issue.clone()));
        let id = store.create_task(|_| from_issue).unwrap().id;
        store.create_task(|_| created("nook/2")).unwrap();

        let tasks = store.tasks().unwrap();
        assert_eq!(tasks[0].id, id);
        assert_eq!(tasks[0].issue, Some(issue));
        assert_eq!(tasks[1].issue, None);
        store.rebuild().unwrap();
        assert_eq!(store.tasks().unwrap(), tasks);
    }

    fn note(text: &str) -> AgentNote {
        AgentNote {
            text: text.to_owned(),
            is_cut: false,
            is_complete: true,
        }
    }

    #[test]
    fn the_last_note_of_a_task_is_kept_until_a_person_decides_and_is_rebuilt() {
        let fixture = Fixture::new();
        let mut store = fixture.open();
        let id = store.create_task(|_| created("nook/1")).unwrap().id;
        store.create_task(|_| created("nook/2")).unwrap();
        let data = |store: &EventStore| {
            let sql = "SELECT data FROM events WHERE kind = 'note_left'";
            let data: String = store.conn.query_row(sql, [], |row| row.get(0)).unwrap();
            serde_json::from_str::<serde_json::Value>(&data).unwrap()
        };

        store.record_note(id, note("first\nmore")).unwrap();
        assert_eq!(
            data(&store),
            serde_json::json!({ "text": "first\nmore", "is_cut": false, "is_complete": true })
        );
        store.record_note(id, note("second")).unwrap();
        let failed = change(TaskState::Preparing, TaskState::NeedsReview, "look");
        let task = store.change_state(id, failed).unwrap();
        assert_eq!(task.note.as_deref(), Some("second"));
        let tasks = store.tasks().unwrap();
        assert_eq!(tasks[1].note, None);
        store.rebuild().unwrap();
        assert_eq!(store.tasks().unwrap(), tasks);

        let approved = StateChanged {
            decision: Some(Decision {
                by: Decider::User,
                commit: "c0ffee".to_owned(),
                verdict: Verdict::Approved { reason: None },
            }),
            ..change(TaskState::NeedsReview, TaskState::Passed, "read")
        };
        assert_eq!(store.change_state(id, approved).unwrap().note, None);
        store.rebuild().unwrap();
        assert_eq!(store.task(id).unwrap().note, None);
    }

    #[test]
    fn a_database_from_before_notes_keeps_its_tasks_and_can_record_one() {
        let fixture = Fixture::new();
        std::fs::create_dir_all(fixture.nook.project_dir(&fixture.project)).unwrap();
        let old = Connection::open(fixture.nook.database(&fixture.project)).unwrap();
        let before = MIGRATIONS
            .iter()
            .position(|migration| migration.contains("COLUMN note"))
            .unwrap();
        for migration in &MIGRATIONS[..before] {
            old.execute_batch(migration).unwrap();
        }
        old.pragma_update(None, "user_version", before).unwrap();
        old.execute_batch(
            r#"
INSERT INTO events (task_id, kind, data, recorded_at) VALUES
(1, 'task_created', '{"branch":"b1","worktree":"/w1","state":"running","reason":"r"}', 1000);
INSERT INTO tasks (id, branch, worktree, state, reason, created_at, state_since) VALUES
(1, 'b1', '/w1', 'running', 'r', 1000, 1000);
"#,
        )
        .unwrap();
        drop(old);

        let mut store = fixture.open();

        let tasks = store.tasks().unwrap();
        assert_eq!(tasks.len(), 1);
        assert_eq!(tasks[0].note, None);
        store.rebuild().unwrap();
        assert_eq!(store.tasks().unwrap(), tasks);
        store.record_note(tasks[0].id, note("look")).unwrap();
        let task = store.task(tasks[0].id).unwrap();
        assert_eq!(task.note.as_deref(), Some("look"));
    }

    #[test]
    fn a_database_from_before_exclusive_checks_keeps_its_tasks_and_can_record_a_wait() {
        let fixture = Fixture::new();
        std::fs::create_dir_all(fixture.nook.project_dir(&fixture.project)).unwrap();
        let old = Connection::open(fixture.nook.database(&fixture.project)).unwrap();
        let before = MIGRATIONS
            .iter()
            .position(|migration| migration.contains("COLUMN waiting_check"))
            .unwrap();
        for migration in &MIGRATIONS[..before] {
            old.execute_batch(migration).unwrap();
        }
        old.pragma_update(None, "user_version", before).unwrap();
        old.execute_batch(
            r#"
INSERT INTO events (task_id, kind, data, recorded_at) VALUES
(1, 'task_created', '{"branch":"b1","worktree":"/w1","state":"verifying","reason":"r"}', 1000),
(1, 'check_started', '{"name":"test","number":1,"total":2}', 1000);
INSERT INTO tasks (id, branch, worktree, state, reason, created_at, state_since, running_check)
VALUES (1, 'b1', '/w1', 'verifying', 'r', 1000, 1000, '{"name":"test","number":1,"total":2}');
"#,
        )
        .unwrap();
        drop(old);

        let mut store = fixture.open();

        let tasks = store.tasks().unwrap();
        assert_eq!(tasks.len(), 1);
        assert_eq!(tasks[0].running_check.as_ref().unwrap().name, "test");
        assert_eq!(tasks[0].waiting_check, None);
        store.rebuild().unwrap();
        assert_eq!(store.tasks().unwrap(), tasks);

        let waiting = CheckWaiting {
            name: "mutants".to_owned(),
            number: 2,
            total: 2,
            waits_for: OtherTask {
                project: Some("web".parse().unwrap()),
                task: TaskId::new(19).unwrap(),
            },
        };
        let id = tasks[0].id;
        store.record_check_waiting(id, waiting.clone()).unwrap();
        let task = store.task(id).unwrap();
        assert_eq!(task.waiting_check.as_deref(), Some(&waiting));
        store.rebuild().unwrap();
        assert_eq!(store.task(id).unwrap(), task);
    }

    #[test]
    fn a_database_from_before_the_names_of_the_checks_keeps_its_tasks_and_can_record_them() {
        let fixture = Fixture::new();
        std::fs::create_dir_all(fixture.nook.project_dir(&fixture.project)).unwrap();
        let old = Connection::open(fixture.nook.database(&fixture.project)).unwrap();
        // The change before this one added the gates that wait.
        let before = MIGRATIONS
            .iter()
            .position(|migration| migration.contains("COLUMN waiting_check"))
            .unwrap()
            + 1;
        for migration in &MIGRATIONS[..before] {
            old.execute_batch(migration).unwrap();
        }
        old.pragma_update(None, "user_version", before).unwrap();
        old.execute_batch(
            r#"
INSERT INTO events (task_id, kind, data, recorded_at) VALUES
(1, 'task_created', '{"branch":"b1","worktree":"/w1","state":"verifying","reason":"r"}', 1000),
(1, 'check_started', '{"name":"test","number":1,"total":2}', 1000);
INSERT INTO tasks (id, branch, worktree, state, reason, created_at, state_since, running_check)
VALUES (1, 'b1', '/w1', 'verifying', 'r', 1000, 1000, '{"name":"test","number":1,"total":2}');
"#,
        )
        .unwrap();
        drop(old);

        let mut store = fixture.open();

        let tasks = store.tasks().unwrap();
        assert_eq!(tasks.len(), 1);
        assert_eq!(tasks[0].running_check.as_ref().unwrap().name, "test");
        let id = tasks[0].id;
        let logs = fixture.nook.task_logs(&fixture.project, id);
        let details = crate::status::details(&store, &logs, id).unwrap();
        assert_eq!(details.unfinished_checks, []);

        let planned = ChecksPlanned {
            checks: vec![PlannedCheck {
                name: "mutants".to_owned(),
                on_fail: OnFail::Review,
            }],
        };
        store.record_checks_planned(id, planned.clone()).unwrap();
        let last = store.events(id).unwrap().pop().unwrap();
        assert_eq!(last.event, Event::ChecksPlanned(planned));
        // What runs stays as it is.
        assert_eq!(store.tasks().unwrap(), tasks);
        store.rebuild().unwrap();
        assert_eq!(store.tasks().unwrap(), tasks);
    }

    #[test]
    fn the_title_of_a_task_is_kept_and_rebuilt() {
        let fixture = Fixture::new();
        let mut store = fixture.open();
        let title = Some("Fix \"it\"".parse().unwrap());
        let with_title = created("nook/1").with_title(title.clone());
        store.create_task(|_| with_title).unwrap();
        store.create_task(|_| created("nook/2")).unwrap();

        let tasks = store.tasks().unwrap();
        assert_eq!(tasks[0].given_title, title);
        assert_eq!(tasks[1].given_title, None);
        store.rebuild().unwrap();
        assert_eq!(store.tasks().unwrap(), tasks);
    }

    #[test]
    fn the_last_pull_request_of_a_task_is_kept_and_rebuilt() {
        let fixture = Fixture::new();
        let mut store = fixture.open();
        let id = store.create_task(|_| created("nook/1")).unwrap().id;
        assert_eq!(store.task(id).unwrap().pull_request, None);
        let pull_request = |commit: &str| PullRequest {
            number: 40,
            url: "https://github.com/yournook/app/pull/40".to_owned(),
            title: "Fix \"it\"".to_owned(),
            commit: commit.to_owned(),
        };

        for commit in ["c1", "c2"] {
            store.record_pull_request(id, pull_request(commit)).unwrap();
        }

        let task = store.task(id).unwrap();
        assert_eq!(task.pull_request, Some(pull_request("c2")));
        store.rebuild().unwrap();
        assert_eq!(store.task(id).unwrap(), task);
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
        let tasks: Vec<_> = snapshot.tasks.into_iter().map(|(task, _)| task).collect();
        assert_eq!(tasks, store.tasks().unwrap());
        assert_eq!(store.active_tasks().unwrap(), 2);
    }

    /// The first task ran a second time from the queue, had a conversation in which nothing
    /// happened, was rechecked, and has another conversation now. The others ran once.
    #[test]
    fn a_database_from_before_the_board_knew_the_runs_has_those_of_the_status() {
        let fixture = Fixture::new();
        std::fs::create_dir_all(fixture.nook.project_dir(&fixture.project)).unwrap();
        let old = Connection::open(fixture.nook.database(&fixture.project)).unwrap();
        let before = MIGRATIONS
            .iter()
            .position(|migration| migration.contains("COLUMN waiting_check"))
            .unwrap();
        for migration in &MIGRATIONS[..before] {
            old.execute_batch(migration).unwrap();
        }
        old.pragma_update(None, "user_version", before).unwrap();
        let insert_event = |task: u64, kind: &str, data: &str| {
            old.execute(
                "INSERT INTO events (task_id, kind, data, recorded_at) VALUES (?1, ?2, ?3, 1000)",
                rusqlite::params![task, kind, data],
            )
            .unwrap();
        };
        let retry = r#","retry":{"prompt":"p","agent":"plain"}"#;
        let talk = r#","retry":{"agent":"plain","interactive":true}"#;
        let ran_often = [
            ("preparing", "running", ""),
            ("running", "verifying", ""),
            ("verifying", "failed", ""),
            ("failed", "queued", retry),
            ("queued", "preparing", ""),
            ("preparing", "running", ""),
            ("running", "verifying", ""),
            ("verifying", "needs_review", ""),
            ("needs_review", "running", talk),
            ("running", "needs_review", r#","back_from":"verifying""#),
            ("needs_review", "verifying", ""),
            ("verifying", "passed", ""),
            ("passed", "running", talk),
        ];
        // It was decided and closed, which starts no run.
        let ran_once = [
            ("preparing", "running", ""),
            ("running", "verifying", ""),
            ("verifying", "needs_review", ""),
            ("needs_review", "passed", ""),
            ("passed", "cleaned", ""),
        ];
        let tasks = [
            (1_u64, "running", &ran_often[..]),
            (2, "cleaned", &ran_once[..]),
            (3, "preparing", &[][..]),
        ];
        for (id, state, changes) in tasks {
            let created = format!(
                r#"{{"branch":"b{id}","worktree":"/w{id}","state":"preparing","reason":"r"}}"#
            );
            insert_event(id, "task_created", &created);
            for (from, to, more) in changes {
                let change = format!(r#"{{"from":"{from}","to":"{to}","reason":"r"{more}}}"#);
                insert_event(id, "state_changed", &change);
            }
            old.execute(
                "INSERT INTO tasks (id, branch, worktree, state, reason, created_at, state_since) \
                 VALUES (?1, ?2, ?3, ?4, 'r', 1000, 1000)",
                rusqlite::params![id, format!("b{id}"), format!("/w{id}"), state],
            )
            .unwrap();
        }
        drop(old);

        let store = fixture.open();

        let on_the_board: Vec<(u64, u32)> = { store.snapshot().unwrap().tasks.into_iter() }
            .map(|(task, runs)| (task.id.get(), TaskOverview::new(task, runs).runs))
            .collect();
        assert_eq!(on_the_board, [(1, 5), (2, 1), (3, 1)]);
        for (id, runs) in on_the_board {
            let id = TaskId::new(id).unwrap();
            let logs = fixture.nook.task_logs(&fixture.project, id);
            let details = crate::status::details(&store, &logs, id).unwrap();
            assert_eq!(details.runs, runs, "task {id}");
        }
    }

    #[test]
    fn every_committed_event_signals_and_a_failed_change_does_not() {
        let fixture = Fixture::new();
        let (sender, mut recorded) = {
            let sender = watch::Sender::new(());
            let receiver = sender.subscribe();
            (sender, receiver)
        };
        let mut store =
            EventStore::open_signaling(&fixture.nook, &fixture.project, sender).unwrap();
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
        assert_eq!(store.start_next(std::num::NonZeroUsize::MIN).unwrap(), None);
        assert!(!signalled(&mut recorded), "no task to start");
    }

    #[test]
    fn open_creates_a_private_database_and_migrates_it() {
        let fixture = Fixture::new();
        let store = fixture.open();
        let version: usize = store
            .conn
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .unwrap();
        assert_eq!(version, MIGRATIONS.len());
        drop(store);

        let path = fixture.nook.database(&fixture.project);
        let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&path), 0o600);
        assert_eq!(mode(&fixture.nook.project_dir(&fixture.project)), 0o700);

        let mut store = fixture.open();
        store.create_task(|_| created("nook/1")).unwrap();
        drop(store);
        assert_eq!(fixture.open().tasks().unwrap().len(), 1);
    }

    #[test]
    fn database_from_a_newer_nook_is_rejected() {
        let fixture = Fixture::new();
        let store = fixture.open();
        store
            .conn
            .pragma_update(None, "user_version", MIGRATIONS.len() + 1)
            .unwrap();
        drop(store);

        let error = EventStore::open(&fixture.nook, &fixture.project).unwrap_err();
        assert!(
            matches!(error, Error::Store(StoreError::DatabaseTooNew { .. })),
            "{error:?}"
        );
        assert!(error.to_string().contains("upgrade nook"), "{error}");
    }
}
