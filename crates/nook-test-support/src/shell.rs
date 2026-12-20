use std::process::id;

/// A shell command that succeeds as long as the calling process, the test, is there.
///
/// A test that is killed drops nothing, so what it started has to look for itself.
/// Put this into a script that runs a loop of its own, and use [`wait_while`] or
/// [`run_until_stopped`] otherwise.
#[must_use]
pub fn test_is_there() -> String {
    format!("kill -0 {} 2>/dev/null", id())
}

/// A shell command that waits as long as the shell command `condition` succeeds, such
/// as `[ ! -e '/a/file' ]`. If the test is gone, it ends the shell with code 1.
///
/// It contains no double quotes and no backslashes if `condition` has none, so it can
/// stand in a string of a `nook.toml`.
#[must_use]
pub fn wait_while(condition: &str) -> String {
    format!(
        "while {condition}; do {} || exit 1; sleep 0.02; done",
        test_is_there()
    )
}

/// A shell command that runs until a signal stops it, or until the test is gone. Use it
/// instead of a long `sleep`.
///
/// It is one process that starts no other, so `exec` can go in front of it. It contains
/// single quotes, but no double quotes and no backslashes.
#[must_use]
pub fn run_until_stopped() -> String {
    format!("perl -e 'sleep 1 while kill 0, {}'", id())
}
