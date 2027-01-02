//! What runs in the terminal of a shell.
//!
//! The system says which processes are in the session of the shell. Its foreground group alone would
//! say nothing of a job in the background.

use std::collections::HashSet;
use std::io;
use std::sync::OnceLock;

use nix::unistd::{Pid, getsid};
use tokio::sync::OnceCell;
use tokio::task::spawn_blocking;

use crate::system::supervisor::names;

/// The ID of a process and its name.
type Process = (i32, String);

/// What was there before a person typed: the shell, and what its profile has started, such as a
/// helper that draws the prompt. Nobody waits for the end of these.
#[derive(Debug, Default)]
pub(crate) struct AtPrompt {
    /// The ID of the shell, which leads its session.
    shell: OnceLock<i32>,
    there: OnceCell<HashSet<Process>>,
}

impl AtPrompt {
    pub(crate) fn set_shell(&self, pgid: u32) {
        let _ = self.shell.set(pgid.cast_signed());
    }

    /// Call this before anything that a person types gets to the shell.
    pub(crate) async fn note(&self) {
        let Some(&shell) = self.shell.get() else {
            return;
        };
        let look = async || {
            let listed = spawn_blocking(move || in_session(shell)).await;
            let listed = listed.expect("listing the processes does not panic");
            // Without a list, everything counts as started by the person.
            let failed = |error: &_| tracing::warn!(%error, "could not look into a terminal");
            listed.inspect_err(failed).unwrap_or_default()
        };
        self.there.get_or_init(look).await;
    }

    /// The names of the programs that a person has started. Call this where it may block.
    pub(crate) fn programs(&self) -> io::Result<Vec<String>> {
        let (Some(&shell), Some(there)) = (self.shell.get(), self.there.get()) else {
            return Ok(Vec::new());
        };
        let started = in_session(shell)?.into_iter();
        let mut started: Vec<_> = started.filter(|it| !there.contains(it)).collect();
        // The oldest one is usually the one that the person knows.
        started.sort_unstable();
        Ok(started.into_iter().map(|(_, name)| name).collect())
    }
}

fn in_session(leader: i32) -> io::Result<HashSet<Process>> {
    let is_in_it =
        |id: i32| getsid(Some(Pid::from_raw(id))).is_ok_and(|session| session.as_raw() == leader);
    let all = names()?.into_iter();
    Ok(all.filter(|(id, _)| is_in_it(*id)).collect())
}

#[cfg(test)]
mod tests;
