//! Experiment 3 (#10): what is the longest Unix socket path that binds, and
//! what error does one byte more give?

use std::io::ErrorKind;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};

use nook_platform_experiments::{os_version, report, short_temp_dir};

const EXPERIMENT: &str = "socket-path";

/// The size of `sockaddr_un.sun_path`, which includes the terminating NUL.
const SUN_PATH_SIZE: usize = if cfg!(target_os = "macos") { 104 } else { 108 };

/// Returns a path in `dir` that is exactly `len` bytes long.
fn path_of_len(dir: &Path, len: usize) -> PathBuf {
    let prefix = dir.as_os_str().as_bytes().len() + 1;
    assert!(
        len > prefix,
        "{len} is too short for a file in {}",
        dir.display()
    );
    dir.join("s".repeat(len - prefix))
}

#[test]
fn the_longest_socket_path_is_one_byte_less_than_sun_path() {
    report(EXPERIMENT, &format!("os: {}", os_version()));
    let dir = short_temp_dir();

    let longest = (dir.as_ref().as_os_str().len() + 2..=200)
        .take_while(|&len| UnixListener::bind(path_of_len(dir.path(), len)).is_ok())
        .last()
        .expect("a short socket path should bind");
    report(
        EXPERIMENT,
        &format!("longest path that binds: {longest} bytes"),
    );
    assert_eq!(longest, SUN_PATH_SIZE - 1);

    let error = UnixListener::bind(path_of_len(dir.path(), longest + 1))
        .expect_err("a path one byte longer should not bind");
    report(
        EXPERIMENT,
        &format!(
            "{} bytes: kind {:?}, raw OS error {:?}, message {error:?}",
            longest + 1,
            error.kind(),
            error.raw_os_error()
        ),
    );
    assert_eq!(error.kind(), ErrorKind::InvalidInput);
}
