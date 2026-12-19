//! Tests that the event store stays usable while the daemon has several
//! connections to it and another process opens and closes it.
//!
//! The other process is this test binary, which runs only the
//! `other_process_fixture` test below.

use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::thread;

use nook_core::Error;
use nook_core::event::TaskCreated;
use nook_core::paths::NookDir;
use nook_core::project::ProjectName;
use nook_core::store::EventStore;
use nook_core::transition::Trigger;
use nook_test_support::TempHome;

const HOME_VAR: &str = "NOOK_STORE_FIXTURE_HOME";
const ROUNDS: usize = 1000;

fn open(nook: &NookDir) -> Result<EventStore, Error> {
    let project: ProjectName = "app".parse().expect("the name is valid");
    EventStore::open(nook, &project)
}

fn open_and_close(nook: &NookDir) {
    for round in 0..ROUNDS {
        let queued = open(nook).and_then(|store| store.has_queued());
        assert!(!queued.unwrap_or_else(|error| panic!("round {round}: {error:?}")));
    }
}

#[test]
#[ignore = "runs only as the other process of `connections_survive_another_process`"]
fn other_process_fixture() {
    if let Some(home) = std::env::var_os(HOME_VAR) {
        open_and_close(&NookDir::new(PathBuf::from(home).join(".nook")));
    }
}

#[test]
fn connections_survive_another_process() {
    let home = TempHome::new();
    let nook = NookDir::new(home.nook_dir());
    drop(open(&nook).expect("the store should be created"));
    let other = Command::new(std::env::current_exe().expect("the test binary has a path"))
        .args([
            "store_processes::other_process_fixture",
            "--exact",
            "--ignored",
        ])
        .env(HOME_VAR, home.path())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("the other process should start");

    thread::scope(|scope| {
        scope.spawn(|| open_and_close(&nook));
        for round in 0..ROUNDS {
            open(&nook)
                .and_then(|mut store| {
                    store.create_task(|id| {
                        let worktree = PathBuf::from(format!("/w/{id}"));
                        TaskCreated::new(Trigger::Run, format!("nook/{id}"), worktree, "r".into())
                            .expect("the task can start so")
                    })
                })
                .unwrap_or_else(|error| panic!("round {round}: {error:?}"));
        }
    });

    let output = other.wait_with_output().expect("the process should finish");
    assert!(output.status.success(), "{output:?}");
    let tasks = open(&nook).and_then(|store| store.tasks());
    assert_eq!(tasks.expect("the tasks should be read").len(), ROUNDS);
}
