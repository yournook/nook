//! How a process ended, in words.

use std::os::unix::process::ExitStatusExt as _;
use std::process::ExitStatus;

pub use nook_protocol::error::*;

pub(crate) fn describe_exit(status: ExitStatus) -> String {
    match (status.code(), status.signal()) {
        (Some(code), _) => format!("exited with code {code}"),
        (None, Some(signal)) => format!("was killed by signal {signal}"),
        (None, None) => "did not succeed".to_owned(),
    }
}

/// How a check ended that has this recorded exit code.
pub(crate) fn describe_exit_code(code: Option<i32>) -> String {
    code.map_or_else(
        || "was killed".to_owned(),
        |code| format!("exited with code {code}"),
    )
}
