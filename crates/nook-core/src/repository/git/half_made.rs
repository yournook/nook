//! `git worktree add` makes the entry of the new worktree file by file, and every git that reads
//! all worktrees fails meanwhile. The [`ProjectLock`](crate::system::lock::ProjectLock) keeps only
//! nook from that, and not a person or an agent.

use std::process::Output;
use std::time::Duration;

pub(crate) const PAUSES: [Duration; 4] = [
    Duration::from_millis(50),
    Duration::from_millis(200),
    Duration::from_millis(800),
    Duration::from_millis(3200),
];

/// A worktree that stays half made is broken, and then the last failure counts. `pause` waits, or
/// says that there is no time for that.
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

fn is_half_made(said: &[u8]) -> bool {
    let said = String::from_utf8_lossy(said);
    said.contains("bad object worktrees/") || said.contains("/commondir: ")
}

#[cfg(test)]
mod tests;
