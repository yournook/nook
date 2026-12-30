use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use nook_test_support::TempHome;
use rusqlite::OpenFlags;

use super::*;
use crate::records::store::fixture::Fixture;
use crate::records::store::{BUSY_TIMEOUT, configure};
use crate::system::error::describe;

/// Only a limit, for a machine that is busy.
const LONGEST: Duration = Duration::from_secs(60);

/// Whether `f` ends while something has the turn of the database at `path`, and does not wait for
/// it. It has to end afterwards.
fn ends_meanwhile(path: &Path, f: impl FnOnce() + Send) -> bool {
    let (has_ended, ended) = mpsc::channel();
    thread::scope(|scope| {
        let ends = alone(path, || {
            // Whoever waits for the turn has it too, so that is one more.
            let turn = turn(path);
            let holders = Arc::strong_count(&turn);
            scope.spawn(move || {
                f();
                has_ended.send(()).unwrap();
            });
            let end = Instant::now() + LONGEST;
            loop {
                if ended.recv_timeout(Duration::from_millis(1)).is_ok() {
                    return true;
                }
                if Arc::strong_count(&turn) > holders {
                    return false;
                }
                assert!(Instant::now() < end, "it neither ended nor waited");
            }
        });
        if !ends {
            ended.recv_timeout(LONGEST).unwrap();
        }
        ends
    })
}

/// The moment in which SQLite closes the file is too short to be hit on purpose. With a pause of a
/// millisecond there, `tests/store_processes.rs` failed in each run if nothing waited.
#[test]
fn a_connection_is_not_opened_while_another_one_is_opened_or_closed() {
    let path = Path::new("/nook-test/opened.db");
    // It is kept, because closing it would wait too.
    let mut conn = None;

    let open = || conn = Some(SharedConnection::open(path, Connection::open_in_memory));

    assert!(!ends_meanwhile(path, open));
    assert!(matches!(conn, Some(Ok(_))));
}

#[test]
fn a_store_is_not_closed_while_another_one_is_opened_or_closed() {
    let temp = Fixture::new();
    let store = temp.open();
    let path = store.path.clone();

    assert!(!ends_meanwhile(&path, || drop(store)));
}

#[test]
fn another_database_does_not_wait() {
    let (temp, other) = (Fixture::new(), Fixture::new());
    let path = temp.open().path.clone();

    assert!(ends_meanwhile(&path, || drop(other.open())));
}

/// SQLite opens the WAL together with the lock that it keeps until the end.
#[test]
fn the_connection_to_a_new_database_has_its_lock_before_the_next_one_may_close() {
    let home = TempHome::new();
    let path = home.path().join("nook.db");

    let _conn = SharedConnection::open(&path, || {
        let conn = Connection::open(&path).unwrap();
        configure(&conn, &path).map(|()| conn)
    })
    .unwrap();

    assert!(home.path().join("nook.db-wal").exists());
}

/// SQLite does not wait by itself if another connection writes when it switches to WAL.
#[test]
fn a_connection_is_opened_once_another_one_has_ended_what_it_writes() {
    let home = TempHome::new();
    let path = home.path().join("nook.db");
    let writes = Connection::open(&path).unwrap();
    writes.execute_batch("BEGIN IMMEDIATE").unwrap();

    let mode: String = thread::scope(|scope| {
        let mode = scope.spawn(|| {
            let conn = Connection::open(&path).unwrap();
            configure(&conn, &path).unwrap();
            conn.pragma_query_value(None, "journal_mode", |row| row.get(0))
        });
        // Long enough for the first try. On a slower machine, that finds the database free.
        thread::sleep(Duration::from_millis(100));
        writes.execute_batch("COMMIT").unwrap();
        mode.join().unwrap().unwrap()
    });

    assert_eq!(mode, "wal");
}

#[test]
fn a_database_that_cannot_be_written_fails_at_once() {
    let home = TempHome::new();
    let path = home.path().join("nook.db");
    std::fs::write(&path, "").unwrap();
    let conn = Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    let start = Instant::now();

    let error = configure(&conn, &path).unwrap_err();

    assert!(describe(&error).contains("readonly"), "{error}");
    assert!(start.elapsed() < BUSY_TIMEOUT, "it was tried again");
}
