//! Tests that the event store stays usable while the daemon has several
//! connections to it and another process opens and closes it.
//!
//! The other process is this test binary, which runs only one of the
//! `…_fixture` tests below.

use std::collections::BTreeSet;
use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::thread;

use nook_core::Error;
use nook_core::records::store::EventStore;
use nook_core::records::transition::Trigger;
use nook_core::repository::project::ProjectName;
use nook_core::system::paths::NookDir;
use nook_protocol::event::TaskCreated;
use nook_test_support::TempHome;
use rusqlite::Connection;
use rustix::fs::{FlockOperation, fcntl_lock};
use rustix::io::Errno;

const HOME_VAR: &str = "NOOK_STORE_FIXTURE_HOME";
/// What `other_process_fixture` prints once it has opened the store.
const IS_RUNNING: &str = "the other process is running";
/// Each one reads the tasks of all before it. Without the locks of SQLite, an open failed
/// before round 300 in most runs, but not in all.
const ROUNDS: usize = 500;

fn open(nook: &NookDir) -> Result<EventStore, Error> {
    let project: ProjectName = "app".parse().expect("the name is valid");
    EventStore::create(nook, &project)
}

fn open_and_close(nook: &NookDir) {
    for round in 0..ROUNDS {
        let queued = open(nook).and_then(|store| store.has_queued());
        assert!(!queued.unwrap_or_else(|error| panic!("round {round}: {error:?}")));
    }
}

/// What SQLite says about the whole database: `ok`, or what is wrong.
fn check(nook: &NookDir) -> rusqlite::Result<String> {
    let database = nook.database(&"app".parse().expect("the name is valid"));
    Connection::open(database)?.query_row("PRAGMA integrity_check", [], |row| row.get(0))
}

/// This test binary, which runs only the test `fixture` for the store in `home`.
fn other_process(home: &TempHome, fixture: &str) -> Command {
    let mut command = Command::new(std::env::current_exe().expect("the test binary has a path"));
    command
        .arg(format!("store_processes::{fixture}"))
        .args(["--exact", "--ignored", "--nocapture"])
        .env(HOME_VAR, home.path())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    command
}

/// The `.nook` that [`other_process`] was given, or `None` if a person runs the fixture.
fn given_nook() -> Option<PathBuf> {
    std::env::var_os(HOME_VAR).map(|home| PathBuf::from(home).join(".nook"))
}

#[test]
#[ignore = "runs only as the other process of `connections_survive_another_process`"]
fn other_process_fixture() {
    if let Some(nook) = given_nook().map(NookDir::new) {
        drop(open(&nook).expect("the store should open"));
        println!("{IS_RUNNING}");
        open_and_close(&nook);
    }
}

#[test]
#[ignore = "runs only as the other process of `a_store_keeps_its_lock_when_it_is_opened_again`"]
fn lock_fixture() {
    if let Some(nook) = given_nook() {
        let database = nook.join("projects/app/nook.db");
        let options = File::options().read(true).write(true).open(database);
        let database = options.expect("the database should be there");
        let locked = fcntl_lock(&database, FlockOperation::NonBlockingLockExclusive);
        assert_eq!(locked, Err(Errno::AGAIN), "a store has it open");
    }
}

/// SQLite takes itself for the only one that has a database open if it can lock all of it.
/// The test below runs into what follows from that only by chance.
#[test]
fn a_store_keeps_its_lock_when_it_is_opened_again() {
    let home = TempHome::new();
    let nook = NookDir::new(home.nook_dir());
    // Both stay open, as in the daemon.
    let _store = open(&nook).expect("the store should be created");
    let _again = open(&nook).expect("the store should open again");

    let output = other_process(&home, "lock_fixture").output();

    let output = output.expect("the other process should start");
    assert!(output.status.success(), "{output:?}");
}

#[test]
fn connections_survive_another_process() {
    let home = TempHome::new();
    let nook = NookDir::new(home.nook_dir());
    drop(open(&nook).expect("the store should be created"));
    let mut other = other_process(&home, "other_process_fixture")
        .spawn()
        .expect("the other process should start");
    // The rounds here could otherwise be over before it has started. Its output stays open
    // until the end, because it still writes to it.
    let mut lines = BufReader::new(other.stdout.take().expect("it is a pipe")).lines();
    let is_running = lines.any(|line| line.is_ok_and(|line| line.contains(IS_RUNNING)));

    let mut made = Vec::new();
    thread::scope(|scope| {
        scope.spawn(|| open_and_close(&nook));
        for round in 0..ROUNDS {
            let task = open(&nook)
                .and_then(|mut store| {
                    store.create_task(|id| {
                        let worktree = PathBuf::from(format!("/w/{id}"));
                        TaskCreated::new(Trigger::Run, format!("nook/{id}"), worktree, "r".into())
                            .expect("the task can start so")
                    })
                })
                .unwrap_or_else(|error| panic!("round {round}: {error:?}"));
            made.push(task.id.get());
        }
    });

    let output = other.wait_with_output().expect("the process should finish");
    assert!(is_running && output.status.success(), "{output:?}");
    let missing = || -> Vec<u64> {
        let tasks = open(&nook).and_then(|store| store.tasks());
        let tasks = tasks.expect("the tasks should be read");
        let found: BTreeSet<u64> = tasks.iter().map(|task| task.id.get()).collect();
        let all = (1..).take(ROUNDS);
        all.filter(|id| !found.contains(id)).collect()
    };
    let lost = missing();
    // Each was committed. This failed once in some hundred runs, so it says what there is to know.
    assert!(
        lost.is_empty(),
        "without {lost:?}, and without {:?} when read again; the IDs were {made:?}, and SQLite says \
         {:?}",
        missing(),
        check(&nook),
    );
}
