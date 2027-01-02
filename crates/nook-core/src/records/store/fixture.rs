use std::path::Path;

use nook_protocol::event::ProcessGroupStarted;
use nook_test_support::{Original, TempHome};
use rusqlite::Connection;

use crate::records::store::{EventStore, Step, Stores};
use crate::repository::project::ProjectName;
use crate::run::account::Accounts;
use crate::run::recovery::event::Leader;
use crate::system::boot::boot_id;
use crate::system::environment::Environment;
use crate::system::paths::NookDir;

pub(crate) use nook_protocol::event::samples::{change, created, note, recorded};

/// As if nook had started a program for the task.
pub(crate) fn group(pgid: u32, started: Option<String>) -> ProcessGroupStarted {
    let leader = Leader {
        pgid,
        started,
        mark: None,
    };
    ProcessGroupStarted::new(leader, boot_id().unwrap())
}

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

impl Stores {
    pub(crate) fn with_steps(nook: NookDir, steps: &'static [Step]) -> Self {
        Self {
            steps,
            ..Self::new(nook)
        }
    }
}

impl EventStore {
    pub(crate) fn conn(&self) -> &Connection {
        &self.conn
    }
}

/// The boot in which the processes of a copied home ran.
pub(crate) const EARLIER_BOOT: &str = "an earlier start";

/// `set` is what follows `SET` in SQL.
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

/// This is for a [copied](TempHome::copy_of) `home`. The events get as old as they were when the
/// original was filled. Each of `others` is a text there and what it is here.
///
/// The process groups are of an [`EARLIER_BOOT`], so that Nook does not look for them: another
/// program can have the ID of one by now.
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

/// A copy of a home must not begin with an open database.
pub(crate) fn assert_closed(database: &Path) {
    // SQLite removes it with the last connection.
    let log = database.with_extension("db-wal");
    assert!(database.exists() && !log.exists(), "the database is open");
}
