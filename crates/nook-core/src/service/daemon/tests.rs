use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::time::Duration;

use nook_protocol::event::ProcessGroupStarted;
use nook_test_support::{TempHome, TestRepo};

use super::{Daemon, SOCKET_PATH_LIMIT, check_socket_path};
use crate::Error;
use crate::records::store::EventStore;
use crate::records::store::fixture::created;
use crate::records::task::TaskState;
use crate::run::recovery::event::Leader;
use crate::run::recovery::recover_without_an_answer;
use crate::system::boot::boot_id;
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
    // The one that was refused leaves the process ID of the first in the file.
    let holder = std::fs::read_to_string(nook.daemon_lock()).unwrap();
    assert_eq!(holder, format!("{}\n", std::process::id()));
    let lock = std::fs::metadata(nook.daemon_lock()).unwrap();
    assert_eq!(lock.permissions().mode() & 0o777, 0o600);

    // Releasing the lock is checked across processes, in the CLI tests. Here
    // another test thread may fork a child that briefly holds a copy of
    // the descriptor, which would make a release check flaky.
    drop(first);
}

#[test]
fn a_socket_path_is_checked_against_the_limit() {
    let path_of_len = |len| PathBuf::from(format!("/{}", "s".repeat(len - 1)));

    check_socket_path(&path_of_len(SOCKET_PATH_LIMIT)).unwrap();

    let message = check_socket_path(&path_of_len(SOCKET_PATH_LIMIT + 1))
        .unwrap_err()
        .to_string();
    let lengths = format!(
        " is {} bytes long, but the limit is {SOCKET_PATH_LIMIT};",
        SOCKET_PATH_LIMIT + 1
    );
    assert!(message.contains(&lengths), "{message}");
}

/// Nobody asks for it, and no client is there.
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
             shorter home directory (set HOME to a shorter path)",
            socket.display(),
            socket.as_os_str().len()
        )
    );
}
