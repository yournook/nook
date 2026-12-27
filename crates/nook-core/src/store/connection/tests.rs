use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use nook_test_support::TempHome;

use super::*;
use crate::store::configure;
use crate::store::fixture::Fixture;

/// Whether `f` ends while something has the turn of the database at `path`. It has to end
/// afterwards.
fn ends_meanwhile(path: &Path, f: impl FnOnce() + Send) -> bool {
    let (has_ended, ended) = mpsc::channel();
    thread::scope(|scope| {
        let ends = alone(path, || {
            scope.spawn(move || {
                f();
                has_ended.send(()).unwrap();
            });
            ended.recv_timeout(Duration::from_millis(300)).is_ok()
        });
        if !ends {
            ended.recv_timeout(Duration::from_secs(10)).unwrap();
        }
        ends
    })
}

/// The moment in which SQLite closes the file is too short to be hit on purpose. With a pause of a
/// millisecond there, `tests/store_processes.rs` failed in each run if nothing waited.
#[test]
fn a_store_is_neither_opened_nor_closed_while_another_one_is() {
    let temp = Fixture::new();
    let store = temp.open();
    let path = store.path.clone();

    assert!(!ends_meanwhile(&path, || drop(temp.open())), "opened");
    assert!(!ends_meanwhile(&path, || drop(store)), "closed");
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
