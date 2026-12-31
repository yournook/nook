//! Reading the worktrees of a repository while somebody adds one.
//!
//! `git worktree add` makes the entry of the new worktree file by file. For a moment, its `commondir`
//! is empty and its `HEAD` names no commit, and every git that reads all worktrees fails then. The
//! [`ProjectLock`](crate::system::lock::ProjectLock) keeps only nook from that, and not a person or an
//! agent.

use std::process::Output;
use std::time::Duration;

/// How long to wait before each new try.
pub(crate) const PAUSES: [Duration; 4] = [
    Duration::from_millis(50),
    Duration::from_millis(200),
    Duration::from_millis(800),
    Duration::from_millis(3200),
];

/// Runs git with `run`, and again after each of the [`PAUSES`] while it fails because a worktree is
/// half made. One that stays so is broken, and then the last failure counts. `pause` waits, or says
/// that there is no time for that.
pub(crate) fn until_whole<E>(
    mut run: impl FnMut() -> Result<Output, E>,
    mut pause: impl FnMut(Duration) -> bool,
) -> Result<Output, E> {
    for wait in PAUSES {
        let output = run()?;
        if output.status.success() || !is_half_made(&output.stderr) || !pause(wait) {
            return Ok(output);
        }
    }
    run()
}

/// Whether a git that failed `said` that it could not read a worktree that can be half made.
fn is_half_made(said: &[u8]) -> bool {
    let said = String::from_utf8_lossy(said);
    said.contains("bad object worktrees/")
        || said.contains("failed to read ") && said.contains("/commondir: ")
}

#[cfg(test)]
mod tests;
