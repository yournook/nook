use std::os::unix::fs::PermissionsExt;
use std::time::Duration;

use nook_protocol::event::ProcessGroupStarted;
use nook_test_support::{TempHome, TestRepo};

use super::{Daemon, SOCKET_PATH_LIMIT, check_socket_path, remove_own_socket};
use crate::Error;
use crate::records::store::EventStore;
use crate::records::store::fixture::created;
use crate::records::task::TaskState;
use crate::run::recovery::event::Leader;
use crate::run::recovery::recover_without_an_answer;
use crate::system::boot::boot_id;
use crate::system::logging::logged;
use crate::system::paths::NookDir;

#[tokio::test]
async fn a_second_daemon_on_the_same_directory_is_refused() {
    let home = TempHome::new();
    let nook = NookDir::new(home.nook_dir());
    let first = Daemon::start(&nook).await.unwrap();

    assert!(matches!(
        Daemon::start(&nook).await,
        Err(Error::DaemonAlreadyRunning { .. })
    ));
    let holder = std::fs::read_to_string(nook.daemon_lock()).unwrap();
    assert_eq!(holder, format!("{}\n", std::process::id()));
    let lock = std::fs::metadata(nook.daemon_lock()).unwrap();
    assert_eq!(lock.permissions().mode() & 0o777, 0o600);

    // That the lock is free now is checked in the CLI tests. Here another test thread may fork a
    // child that briefly holds a copy of the descriptor.
    drop(first);
}

#[tokio::test]
async fn a_daemon_looks_again_at_what_the_system_did_not_say_at_its_start() {
    let home = TempHome::new();
    let nook = NookDir::new(home.nook_dir());
    let mut daemon = Daemon::start(&nook).await.unwrap();
    let repo = TestRepo::init(home.path().join("repo"));
    home.register_project("app", repo.path());
    let mut store = EventStore::create(&nook, &"app".parse().unwrap()).unwrap();
    let id = store.create_task(|_| created("nook/1")).unwrap().id;
    let leader = Leader {
        // No process has an ID as high as this.
        pgid: i32::MAX.unsigned_abs(),
        started: Some("then".to_owned()),
        mark: None,
    };
    let started = ProcessGroupStarted::new(leader, boot_id().unwrap());
    store.record_process_group(id, started).unwrap();
    daemon.recovered = recover_without_an_answer(&nook).await;
    assert_eq!(store.task(id).unwrap().state, TaskState::Preparing);

    let runs = tokio::spawn(daemon.run());

    let ends = async {
        while store.task(id).unwrap().state != TaskState::Error {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    let in_time = tokio::time::timeout(Duration::from_secs(60), ends).await;
    in_time.expect("the task ends");
    runs.abort();
}

#[tokio::test]
async fn a_daemon_whose_socket_path_is_too_long_names_the_path() {
    let home = TempHome::new();
    let nook = NookDir::new(home.path().join("n".repeat(SOCKET_PATH_LIMIT)));

    let error = Daemon::start(&nook).await.unwrap_err();

    let socket = nook.socket();
    assert_eq!(
        error.to_string(),
        format!(
            "the socket path {} is {} bytes long, but the limit is {SOCKET_PATH_LIMIT}; use a \
             directory with a shorter path (set NOOK_DATA_DIR to one)",
            socket.display(),
            socket.as_os_str().len()
        )
    );
}

#[test]
fn a_socket_path_can_have_exactly_the_limit() {
    let path = |length| std::path::PathBuf::from("s".repeat(length));
    check_socket_path(&path(SOCKET_PATH_LIMIT)).unwrap();
    check_socket_path(&path(SOCKET_PATH_LIMIT + 1)).unwrap_err();
}

#[tokio::test]
async fn what_is_no_socket_stays_in_the_place_of_the_socket() {
    let home = TempHome::new();
    let nook = NookDir::new(home.nook_dir());
    std::fs::create_dir(nook.root()).unwrap();
    std::fs::write(nook.socket(), "mine").unwrap();

    let error = Daemon::start(&nook).await.unwrap_err().to_string();

    let says = format!(
        "could not set up the daemon socket {}",
        nook.socket().display()
    );
    assert!(error.starts_with(&says), "{error}");
    assert_eq!(std::fs::read_to_string(nook.socket()).unwrap(), "mine");
}

#[test]
fn the_log_says_why_the_socket_stays_but_not_that_somebody_else_removed_it() {
    let home = TempHome::new();
    let socket = home.path().join("daemon.sock");
    let ((), log) = logged(|| remove_own_socket(&socket));
    assert_eq!(log, "");

    std::fs::create_dir(&socket).unwrap();
    let ((), log) = logged(|| remove_own_socket(&socket));
    assert!(log.contains("could not remove the socket"), "{log}");
}
