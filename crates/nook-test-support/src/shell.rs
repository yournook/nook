use std::process::id;

use crate::agent::quote;

/// A shell command that succeeds as long as the calling process, the test, is there.
///
/// A test that is killed drops nothing, so what it started has to look for itself.
/// Put this into a loop that works, such as one that makes commits, by the name
/// `{test_is_there}`. It is not for a loop that waits: each round of that would start a
/// `sleep`. The functions that wait are one process each and look for the test themselves.
#[must_use]
pub fn test_is_there() -> String {
    format!("kill -0 {} 2>/dev/null", id())
}

/// A shell command that waits until there is something at `path`, which is a word of the
/// shell, such as `'/a/file'` or `"$home/go"` with its quotes.
///
/// Like every function here that waits, it is at most one process, which starts no other. If the
/// test is gone, it ends the shell with code 1. It contains single quotes and a `$`, so it
/// cannot stand in quotes of the shell, but it can stand in a string of a `nook.toml` if
/// `path` can.
///
/// A shell runs a trap only after the command in the foreground has ended. A script whose
/// traps have to run while it waits needs [`wait_with_traps`].
#[must_use]
pub fn wait_until_exists(path: &str) -> String {
    format!("[ -e {path} ] || {}", wait_while("!-e $ARGV[0]", path))
}

/// A shell command that waits until nothing is at `path` anymore. See
/// [`wait_until_exists`].
#[must_use]
pub fn wait_while_exists(path: &str) -> String {
    format!("[ ! -e {path} ] || {}", wait_while("-e $ARGV[0]", path))
}

/// A shell command that waits until the file at `path` is there and not empty. See
/// [`wait_until_exists`].
#[must_use]
pub fn wait_until_written(path: &str) -> String {
    format!("[ -s {path} ] || {}", wait_while("!-s $ARGV[0]", path))
}

/// A shell command that waits until the file at `path` has at most `bytes` bytes. See
/// [`wait_until_exists`].
#[must_use]
pub fn wait_while_larger(path: &str, bytes: u64) -> String {
    wait_while(&format!("(-s $ARGV[0]) > {bytes}"), path)
}

/// A shell command that waits until the clock shows another second than when it started.
/// See [`wait_until_exists`].
#[must_use]
pub fn wait_for_a_new_second() -> String {
    // `$^T` is the time when perl started.
    wait_while("time == $^T", "")
}

/// A shell command that waits until the terminal that is its input has this size. See
/// [`wait_until_exists`].
#[must_use]
pub fn wait_for_window_size(rows: u16, columns: u16) -> String {
    // TIOCGWINSZ, which perl has no name for.
    let request = if cfg!(target_os = "macos") {
        0x4008_7468
    } else {
        0x5413
    };
    let differs = format!(
        "(!ioctl(STDIN, {request}, $size = q(8 bytes.)) || \
         join(q( ), unpack q(SS), $size) ne q({rows} {columns}))"
    );
    wait_while(&differs, "")
}

/// `condition` is an expression of perl, in which `$ARGV[0]` is the word `argument`.
fn wait_while(condition: &str, argument: &str) -> String {
    format!(
        "perl -e 'select undef, undef, undef, 0.02 \
         while {condition} && (kill(0, {}) || exit 1)' {argument} || exit 1",
        id()
    )
}

/// `waits`, a shell command of one of the functions here that wait for a file, but the
/// traps of the script run while it waits.
#[must_use]
pub fn wait_with_traps(waits: &str) -> String {
    // A trap ends `wait`, so the loop goes round only once for each signal.
    let test_is_there = test_is_there();
    format!("{{ {waits}; }} & until wait $!; do {test_is_there} || exit 1; done")
}

/// A shell command that prints `text` every 0.1 seconds, `times` times. If the test is
/// gone, it ends the shell with code 1. It is one process that starts no other.
#[must_use]
pub fn keep_printing(text: &str, times: u32) -> String {
    format!(
        "perl -e '$| = 1; (kill(0, {}) || exit 1), print($ARGV[0]), \
         select(undef, undef, undef, 0.1) for 1..{times}' {} || exit 1",
        id(),
        quote(text)
    )
}

/// A shell command that runs until a signal stops it, or until the test is gone. Use it
/// instead of a long `sleep`.
///
/// It is one process that starts no other, so `exec` can go in front of it. It contains
/// single quotes, but no double quotes, no backslashes and no `$`. If the script has a trap
/// that ends it, run this in the background, and then `wait`.
#[must_use]
pub fn run_until_stopped() -> String {
    format!("perl -e 'sleep 1 while kill 0, {}'", id())
}
