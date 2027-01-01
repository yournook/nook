use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::os::unix::process::ExitStatusExt as _;
use std::process::Command;

use nook_protocol::event::RecordedEvent;
use nook_protocol::protocol::Snapshot;
use rusqlite::types::Value;
use rustix::process::{Signal, getpid, kill_process};

use super::*;
use crate::records::store::fixture::Fixture;
use crate::records::store::{EventStore, SCHEMA, Stores};
use crate::records::task::Task;
use crate::system::error::describe;

/// What nook 0.1.0 wrote, with tasks in every state.
const RELEASE: &str = include_str!("../../../../../nook-cli/tests/fixtures/releases/60.sql");

/// From two versions that never were to the own one.
pub(in crate::records::store) const MADE_UP: &[Step] = &[add_a_table, rename_a_table];

fn add_a_table(tx: &Transaction<'_>) -> rusqlite::Result<()> {
    tx.execute_batch(include_str!("../refs_read.sql"))
}

fn rename_a_table(tx: &Transaction<'_>) -> rusqlite::Result<()> {
    tx.execute_batch("ALTER TABLE stops RENAME TO project_stop")
}

fn write(database: &Path, sql: &str) {
    fs::create_dir_all(database.parent().unwrap()).unwrap();
    let conn = Connection::open(database).unwrap();
    let wal = "PRAGMA journal_mode = wal;";
    conn.execute_batch(&format!("{wal} {sql}")).unwrap();
}

/// As the steps in [`MADE_UP`] expect it, which end at the own version: that of the release after the
/// real steps, without what the ones made up do.
pub(in crate::records::store) fn write_older(database: &Path) {
    write(database, RELEASE);
    convert(database, STEPS).unwrap();
    let _ = fs::remove_file(copy_of(database));
    let version = VERSION as usize - MADE_UP.len();
    write(
        database,
        &format!(
            "DROP TABLE refs_read;
             ALTER TABLE project_stop RENAME TO stops;
             PRAGMA user_version = {version};"
        ),
    );
}

fn older() -> (Fixture, PathBuf) {
    let fixture = Fixture::new();
    let database = fixture.nook.database(&fixture.project);
    write_older(&database);
    (fixture, database)
}

fn open(fixture: &Fixture, steps: &'static [Step]) -> Result<EventStore, Error> {
    Stores::with_steps(fixture.nook.clone(), steps).open(&fixture.project)
}

fn read(store: &EventStore) -> (Snapshot, Vec<RecordedEvent>) {
    let events = store.events_after(0, usize::MAX >> 1).unwrap();
    (store.snapshot().unwrap(), events)
}

/// The version, the tables, and the rows.
fn content(database: &Path) -> Vec<Vec<Value>> {
    let conn = Connection::open(database).unwrap();
    let rows = |sql: &str| -> Vec<Vec<Value>> {
        let mut statement = conn.prepare(sql).unwrap();
        let columns = 0..statement.column_count();
        let row = |row: &rusqlite::Row<'_>| columns.clone().map(|at| row.get(at)).collect();
        let rows = statement.query_map([], row).unwrap();
        rows.map(Result::unwrap).collect()
    };
    let mut content = rows("PRAGMA user_version");
    let tables = rows("SELECT name, sql FROM sqlite_schema ORDER BY type = 'table', name");
    for table in tables {
        if let Value::Text(name) = &table[0]
            && conn.table_exists(None, name.as_str()).unwrap()
        {
            content.extend(rows(&format!("SELECT * FROM {name}")));
        }
        content.push(table);
    }
    content
}

fn files(database: &Path) -> Vec<String> {
    let entries = fs::read_dir(database.parent().unwrap()).unwrap();
    let mut files: Vec<_> = entries
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    files.sort();
    files
}

#[test]
fn everything_is_there_again_after_a_conversion_over_two_versions() {
    let original = Fixture::new();
    write(&original.nook.database(&original.project), RELEASE);
    let expected = read(&open(&original, STEPS).unwrap());
    let (snapshot, _) = &expected;
    let has = |is: fn(&Task) -> bool| snapshot.tasks.iter().any(is);
    assert!(has(|task| !task.after.is_empty()) && has(|task| task.pull_request.is_some()));
    let (fixture, database) = older();
    let before = content(&database);

    let store = open(&fixture, MADE_UP).unwrap();

    assert_eq!(read(&store), expected);
    assert_eq!(store.stop().unwrap(), None);
    drop(store);
    assert_eq!(read(&open(&fixture, MADE_UP).unwrap()), expected);

    let copy = copy_of(&database);
    assert_eq!(content(&copy), before);
    let mode = fs::metadata(&copy).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
    // Somebody who goes back renames the copy.
    let back = Fixture::new();
    let database = back.nook.database(&back.project);
    fs::create_dir_all(database.parent().unwrap()).unwrap();
    fs::rename(&copy, &database).unwrap();
    assert_eq!(read(&open(&back, MADE_UP).unwrap()), expected);
}

/// The copy of an earlier conversion is replaced, and what is left of one that was killed is
/// removed.
#[test]
fn only_the_copy_of_the_last_conversion_is_kept() {
    let (fixture, database) = older();
    let before = content(&database);
    let copy = copy_of(&database);
    fs::write(&copy, "of an earlier conversion").unwrap();
    fs::write(copy.with_extension("db.part"), "not all of it").unwrap();

    drop(open(&fixture, MADE_UP).unwrap());

    assert_eq!(files(&database), ["nook-before-update.db", "nook.db"]);
    assert_eq!(content(&copy), before);
}

#[test]
fn without_a_copy_nothing_is_converted() {
    let (fixture, database) = older();
    let before = content(&database);
    // Nobody can remove this like a file.
    let part = copy_of(&database).with_extension("db.part");
    fs::create_dir(&part).unwrap();

    open(&fixture, MADE_UP).unwrap_err();
    assert_eq!(content(&database), before);
    assert!(remove(&part).is_err());

    fs::remove_dir(&part).unwrap();
    open(&fixture, MADE_UP).unwrap();
    remove(&part).unwrap();
}

#[test]
fn the_size_of_a_database_has_what_is_only_in_its_log_yet() {
    let (_fixture, database) = older();
    let whole = fs::metadata(&database).unwrap().len();
    let log = database.with_extension("db-wal");
    let _ = fs::remove_file(&log);
    assert_eq!(size(&database), whole);

    fs::write(&log, [0; 1000]).unwrap();

    assert_eq!(size(&database), whole + 1000);
}

fn fail(tx: &Transaction<'_>) -> rusqlite::Result<()> {
    tx.execute_batch("INSERT INTO nowhere VALUES (1)")
}

fn fill_the_disk(tx: &Transaction<'_>) -> rusqlite::Result<()> {
    tx.pragma_update(None, "max_page_count", 1)?;
    write_a_lot(tx)
}

fn write_a_lot(tx: &Transaction<'_>) -> rusqlite::Result<()> {
    tx.execute_batch(
        "CREATE TABLE much (id INTEGER PRIMARY KEY, data BLOB);
         WITH RECURSIVE n (i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 1000)
         INSERT INTO much SELECT i, randomblob(4000) FROM n;",
    )
}

#[test]
fn a_step_that_fails_leaves_the_database_as_it_was_and_the_next_open_converts_it() {
    let (fixture, database) = older();
    let before = content(&database);
    let cases: [(&'static [Step], _, _); 2] = [
        (&[add_a_table, fail], ": ", "no such table: nowhere"),
        (
            &[add_a_table, fill_the_disk],
            "; the disk is full, and this needs up to 0.",
            "full",
        ),
    ];
    for (steps, needs, why) in cases {
        let error = describe(&open(&fixture, steps).unwrap_err());

        let says = format!(
            "could not convert the database {} of an older version of nook, so it stays as it \
             was{needs}",
            database.display()
        );
        assert!(error.starts_with(&says) && error.contains(why), "{error}");
        // This also shows that the lock is gone.
        assert_eq!(content(&database), before);
    }

    open(&fixture, MADE_UP).unwrap();
}

/// A change that is as good as done, apart from the commit.
fn die(tx: &Transaction<'_>) -> rusqlite::Result<()> {
    rename_a_table(tx)?;
    tx.pragma_update(None, "cache_size", 1)?;
    write_a_lot(tx)?;
    kill_process(getpid(), Signal::KILL).unwrap();
    unreachable!("it is killed");
}

#[test]
fn a_daemon_that_is_killed_meanwhile_leaves_the_database_as_it_was() {
    const CHILD: &str = "NOOK_TEST_CONVERTS";
    if let Some(database) = std::env::var_os(CHILD) {
        convert(Path::new(&database), &[add_a_table, die]).unwrap();
        return;
    }
    let (fixture, database) = older();
    let before = content(&database);
    let name = "a_daemon_that_is_killed_meanwhile_leaves_the_database_as_it_was";
    let mut child = Command::new(std::env::current_exe().unwrap());
    child
        .args([
            "--exact",
            &format!("records::store::convert::tests::{name}"),
        ])
        .env(CHILD, &database);

    let output = crate::system::spawn::output(&mut child).unwrap();

    assert_eq!(output.status.signal(), Some(9), "{output:?}");
    let log = fs::metadata(database.with_extension("db-wal")).unwrap();
    assert!(
        log.len() > 1_000_000,
        "it wrote nothing before it was killed"
    );
    assert_eq!(content(&database), before);
    open(&fixture, MADE_UP).unwrap();
}

fn is_closed_to_others(database: &Path) -> bool {
    let other = Connection::open(database).unwrap();
    other.busy_timeout(Duration::ZERO).unwrap();
    let read = other.query_row("SELECT count(*) FROM events", [], |_| Ok(()));
    let wrote = other.execute_batch("BEGIN IMMEDIATE; ROLLBACK");
    let is_busy = |done: &rusqlite::Result<()>| {
        let code = done
            .as_ref()
            .err()
            .and_then(rusqlite::Error::sqlite_error_code);
        code == Some(ErrorCode::DatabaseBusy)
    };
    assert_eq!(is_busy(&read), is_busy(&wrote), "{read:?} {wrote:?}");
    assert_eq!(is_busy(&read), read.is_err(), "{read:?}");
    is_busy(&read)
}

#[test]
fn nobody_else_reads_or_writes_from_before_the_copy_until_the_end() {
    fn look(tx: &Transaction<'_>) -> rusqlite::Result<()> {
        assert!(is_closed_to_others(Path::new(tx.path().unwrap())));
        rename_a_table(tx)
    }
    let (fixture, database) = older();
    assert!(!is_closed_to_others(&database));

    let conn = open_alone(&database, Duration::ZERO).unwrap();
    assert!(is_closed_to_others(&database), "before the copy");
    copy(&conn, &database).unwrap();
    assert!(is_closed_to_others(&database), "after the copy");
    drop(conn);
    assert!(!is_closed_to_others(&database));

    let store = open(&fixture, &[add_a_table, look]).unwrap();
    assert!(!is_closed_to_others(&database));
    // A store that does nothing counts too.
    let busy = open_alone(&database, Duration::ZERO).unwrap_err();
    assert_eq!(busy.sqlite_error_code(), Some(ErrorCode::DatabaseBusy));
    drop(store);
    open_alone(&database, Duration::ZERO).unwrap();
}

/// Without the quotes that SQLite adds to a new name.
fn tables(database: &Path) -> Vec<String> {
    let conn = Connection::open(database).unwrap();
    let sql = "SELECT replace(sql, '\"', '') FROM sqlite_schema ORDER BY name";
    let mut statement = conn.prepare(sql).unwrap();
    let tables = statement.query_map([], |row| row.get(0)).unwrap();
    tables.map(Result::unwrap).collect()
}

#[test]
fn a_converted_database_has_the_tables_of_a_new_one() {
    let new = Fixture::new();
    drop(new.open());
    let released = Fixture::new();
    write(&released.nook.database(&released.project), RELEASE);
    let (made_up, _) = older();
    for (fixture, steps) in [(released, STEPS), (made_up, MADE_UP)] {
        drop(open(&fixture, steps).unwrap());

        let [tables, expected] =
            [&fixture, &new].map(|fixture| tables(&fixture.nook.database(&fixture.project)));
        assert_eq!(tables, expected);
    }
}

/// See [`Step`].
#[test]
fn each_table_has_a_key_that_is_the_same_in_a_copy() {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch(SCHEMA).unwrap();
    let without: Vec<String> = conn
        .prepare(
            "SELECT name FROM sqlite_schema AS t WHERE type = 'table' AND NOT EXISTS
                 (SELECT 1 FROM pragma_table_info(t.name) GROUP BY t.name
                  HAVING sum(pk) = 1 AND sum(pk AND type = 'INTEGER') = 1)",
        )
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert_eq!(without, [""; 0]);
}
