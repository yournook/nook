use std::process::id;

use crate::agent::quote;

/// The first argument of `stay` and `wait` is the ID of the test.
#[must_use]
pub fn fakes() -> &'static str {
    env!("NOOK_TEST_FAKES")
}

fn command(name: &str, words: &str) -> String {
    let command = format!("{} {name} {} {words}", quote(fakes()), id());
    command.trim_end().to_owned()
}

/// A shell command that succeeds as long as the test is there.
///
/// A test that is killed drops nothing, so what it started has to look for itself. This is for a
/// loop that works. One that waits would start a `sleep` in each round. The functions that wait
/// look for the test themselves.
#[must_use]
pub fn test_is_there() -> String {
    format!("kill -0 {} 2>/dev/null", id())
}

/// The `path` is a word of the shell, such as `'/a/file'` or `"$home/go"` with its quotes.
///
/// Like every function here that waits, it is at most one process, which starts no other. If the
/// test is gone, it ends the shell with code 1. It contains single quotes, so it cannot stand in
/// those of the shell, but it can stand in a string of a `nook.toml` if `path` can.
///
/// A shell runs a trap only after the command in the foreground has ended. A script whose traps
/// have to run while it waits needs [`wait_with_traps`].
#[must_use]
pub fn wait_until_exists(path: &str) -> String {
    format!("[ -e {path} ] || {}", wait_for("exists", path))
}

/// See [`wait_until_exists`].
#[must_use]
pub fn wait_while_exists(path: &str) -> String {
    format!("[ ! -e {path} ] || {}", wait_for("gone", path))
}

/// Waits until the file is there and not empty. See [`wait_until_exists`].
#[must_use]
pub fn wait_until_written(path: &str) -> String {
    format!("[ -s {path} ] || {}", wait_for("written", path))
}

/// See [`wait_until_exists`].
#[must_use]
pub fn wait_while_larger(path: &str, bytes: u64) -> String {
    wait_for("smaller", &format!("{path} {bytes}"))
}

/// Waits until the clock shows another second. See [`wait_until_exists`].
#[must_use]
pub fn wait_for_a_new_second() -> String {
    wait_for("second", "")
}

/// Waits until the terminal that is its input has this size. See [`wait_until_exists`].
#[must_use]
pub fn wait_for_window_size(rows: u16, columns: u16) -> String {
    wait_for("size", &format!("{rows} {columns}"))
}

fn wait_for(what: &str, words: &str) -> String {
    command("wait", &format!("{what} {words} || exit 1"))
}

/// The traps of the script run while it `waits`, a command of one of the functions here that wait
/// for a file.
#[must_use]
pub fn wait_with_traps(waits: &str) -> String {
    // A trap ends `wait`, so the loop goes round only once for each signal.
    let test_is_there = test_is_there();
    format!("{{ {waits}; }} & until wait $!; do {test_is_there} || exit 1; done")
}

/// If the test is gone, it ends the shell with code 1. It is one process that starts no other.
#[must_use]
pub fn keep_printing(text: &str, times: u32) -> String {
    command("print", &format!("{times} {} || exit 1", quote(text)))
}

/// Use it instead of a long `sleep`, because it ends when the test is gone.
///
/// It is one process that starts no other, so `exec` can go in front of it. It contains single
/// quotes, but no double quotes, no backslashes and no `$`. If the script has a trap that ends it,
/// run this in the background, and then `wait`.
#[must_use]
pub fn run_until_stopped() -> String {
    stay_after("")
}

/// The process does `steps` first, in words of the shell, such as `setsid pid "$TMPDIR/pid"`.
/// `stay` in `nook-fakes` says which there are. As with every program of macOS, nobody sees its
/// environment there.
#[must_use]
pub fn stay_after(steps: &str) -> String {
    command("stay", steps)
}
