//! What the tests of the store share with those of the features that record in it.

use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use nook_test_support::{Original, TempHome};
use rusqlite::Connection;

use crate::account::Accounts;
use crate::environment::Environment;
use crate::event::{AgentNote, Event, RecordedEvent, StateChanged, TaskCreated};
use crate::paths::NookDir;
use crate::project::ProjectName;
use crate::queue::Priority;
use crate::store::EventStore;
use crate::task::{TaskId, TaskState};

pub(crate) struct Fixture {
    _temp: TempHome,
    pub(crate) nook: NookDir,
    pub(crate) project: ProjectName,
}

impl Fixture {
    pub(crate) fn new() -> Self {
        let temp = TempHome::new();
        let nook = NookDir::new(temp.nook_dir());
        Self {
            _temp: temp,
            nook,
            project: "app".parse().unwrap(),
        }
    }

    pub(crate) fn open(&self) -> EventStore {
        EventStore::create(&self.nook, &self.project).unwrap()
    }

    pub(crate) fn accounts(&self) -> Accounts {
        Accounts::new(self.nook.clone(), Environment::default())
    }
}

impl EventStore {
    /// The database, for a test outside of the store that looks at what is stored.
    pub(crate) fn conn(&self) -> &Connection {
        &self.conn
    }
}

/// The boot in which the processes of a copied home ran.
pub(crate) const EARLIER_BOOT: &str = "an earlier start";

/// Changes the events in `database` as `set` says, which is what follows `SET` in SQL.
pub(crate) fn update_events(database: &Path, set: &str) {
    let database = Connection::open(database).unwrap();
    // The events are append-only, so the trigger that says so steps aside meanwhile.
    let changed = database.execute_batch(&format!(
        "BEGIN;
         DROP TRIGGER events_are_not_updated;
         UPDATE events SET {set};
         CREATE TRIGGER events_are_not_updated BEFORE UPDATE ON events
         BEGIN
             SELECT RAISE(ABORT, 'events are append-only');
         END;
         COMMIT;"
    ));
    changed.unwrap();
}

/// Lets the events in the `database` of a [copied](TempHome::copy_of) `home` be about that home,
/// and as old as they were when the original was filled. Each of `others` is a text there and what
/// it is here.
///
/// The process groups are of an [`EARLIER_BOOT`], so that Nook does not look for them: the original
/// can be so old that another program has the ID of one by now.
pub(crate) fn move_events(
    database: &Path,
    original: &Original,
    home: &Path,
    others: &[(&str, &str)],
) {
    let [was, is] = [original.path.as_path(), home].map(|home| home.to_str().unwrap());
    let texts = [&[(was, is)], others].concat();
    let moved = texts.iter().fold("data".to_owned(), |data, (was, is)| {
        format!("replace({data}, '{was}', '{is}')")
    });
    let moved = format!(
        "CASE WHEN json_type(data, '$.boot_id') IS NULL THEN {moved} \
         ELSE json_set({moved}, '$.boot_id', '{EARLIER_BOOT}') END"
    );
    let age = original.age.as_millis();
    update_events(
        database,
        &format!("data = {moved}, recorded_at = recorded_at + {age}"),
    );
}

/// Fails if something still has `database` open, which a copy of its home must not begin with.
pub(crate) fn assert_closed(database: &Path) {
    // SQLite removes it with the last connection.
    let log = database.with_extension("db-wal");
    assert!(database.exists() && !log.exists(), "the database is open");
}

pub(crate) fn created(branch: &str) -> TaskCreated {
    TaskCreated {
        branch: branch.to_owned(),
        worktree: PathBuf::from("/n/worktrees/app").join(branch.replace('/', "-")),
        state: TaskState::Preparing,
        reason: "started".to_owned(),
        prompt: None,
        agent: Some("fake".to_owned()),
        scope: Vec::new(),
        interactive: false,
        issue: None,
        title: None,
        by_label: false,
        after: Vec::new(),
        blocked_by: Vec::new(),
        priority: Priority::Normal,
        from_file: None,
        reach: None,
        by_lead: None,
    }
}

pub(crate) fn change(from: TaskState, to: TaskState, reason: &str) -> StateChanged {
    StateChanged {
        from,
        to,
        reason: reason.to_owned(),
        decision: None,
        retry: None,
        interrupted: false,
        resumes: false,
        or_anew: false,
        conversation_gone: false,
        agent_in_doubt: false,
        back_from: None,
        more_time: Vec::new(),
        usage_limit: None,
        unused: None,
        failure: None,
        auto_retry: false,
        rule: None,
        limit_step: None,
        run_end: None,
        stopped_by: None,
        branch_unread: false,
    }
}

/// These events of task 1 as the store returns them, numbered from 1 on.
pub(crate) fn recorded(events: impl IntoIterator<Item = Event>) -> Vec<RecordedEvent> {
    let numbered = (1..).zip(events);
    numbered
        .map(|(seq, event)| RecordedEvent {
            seq,
            task: TaskId::new(1).unwrap(),
            recorded_at: UNIX_EPOCH,
            event,
        })
        .collect()
}

pub(crate) fn note(text: &str) -> AgentNote {
    AgentNote {
        text: text.to_owned(),
        is_cut: false,
        is_complete: true,
        before_sent_back: false,
    }
}
