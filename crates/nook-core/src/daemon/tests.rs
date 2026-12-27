use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

use nook_test_support::TempHome;

use super::{Daemon, LockHolder, SOCKET_PATH_LIMIT, check_socket_path};
use crate::Error;
use crate::paths::NookDir;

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
    let holder = LockHolder::Daemon(Some(rustix::process::getpid()));
    assert_eq!(LockHolder::find(&nook).unwrap(), holder);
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
