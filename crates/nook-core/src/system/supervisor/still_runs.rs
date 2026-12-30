//! Whether something still runs of the processes that a shutdown has taken over.

use std::collections::HashSet;
use std::io;
use std::time::Duration;

use nix::unistd::{Pid, getpgid, getsid};
use tokio::sync::Mutex;
use tokio::task::spawn_blocking;
use tokio::time::{Instant, sleep};

use super::process_ids;

/// How long nobody lists the processes again. Longer than the other waits for a group, because this
/// lists every process of the computer.
pub(super) const LIST_INTERVAL: Duration = Duration::from_millis(100);

/// The last list of the processes, which everyone shares who waits for the shutdown: several tasks,
/// and several groups of each.
///
/// The daemon starts nothing anymore while it shuts down. So a list is as good for whoever asks a
/// moment later.
#[derive(Debug, Default)]
pub(super) struct StillRuns(Mutex<Option<Listed>>);

#[derive(Debug)]
struct Listed {
    at: Instant,
    /// The [`groups_and_sessions`] then, or `None` if nobody knows.
    running: Option<HashSet<i32>>,
}

impl StillRuns {
    /// Waits until none of the groups and sessions `ids` is among those that `list` returns.
    ///
    /// That can take long, or hang, so it runs on another thread, and only once at a time. As long as
    /// it hangs or fails, this waits, and nothing else does.
    ///
    /// One list is no proof: a process that starts another one and exits while the list is made can be
    /// in it as the only one of the two, and nobody can tell anymore where it was. The other one is in
    /// the next list.
    pub(super) async fn until_none_of(
        &self,
        ids: &[i32],
        list: impl Fn() -> io::Result<HashSet<i32>> + Clone + Send + 'static,
    ) {
        if ids.is_empty() {
            return;
        }
        let mut was_missing = false;
        loop {
            let is_missing = !self.is_any_of(ids, list.clone()).await;
            if is_missing && was_missing {
                return;
            }
            was_missing = is_missing;
            // After that, the last list is too old for this to look at it once more.
            sleep(LIST_INTERVAL).await;
        }
    }

    async fn is_any_of(
        &self,
        ids: &[i32],
        list: impl Fn() -> io::Result<HashSet<i32>> + Send + 'static,
    ) -> bool {
        let mut shared = self.0.lock().await;
        let listed = match shared.take() {
            Some(listed) if listed.at.elapsed() < LIST_INTERVAL => listed,
            _ => {
                let running = spawn_blocking(list).await;
                let running = running.expect("listing the processes does not panic");
                let failed = |error: &_| tracing::debug!(%error, "could not list the processes");
                Listed {
                    running: running.inspect_err(failed).ok(),
                    at: Instant::now(),
                }
            }
        };
        let running = &shared.insert(listed).running;
        // If nobody knows, they can be there.
        { running.as_ref() }.is_none_or(|running| ids.iter().any(|id| running.contains(id)))
    }
}

/// The IDs of every group and every session in which a process can still do something. One that has
/// exited stays in both until its parent reaps it, which may never happen, for example in a
/// container.
///
/// # Errors
///
/// Fails as [`process_ids`] does.
pub(super) fn groups_and_sessions() -> io::Result<HashSet<i32>> {
    let ids = process_ids()?.into_iter().map(Pid::from_raw);
    // An error means that the process has ended.
    let of_each = ids.flat_map(|id| [getpgid(Some(id)), getsid(Some(id))]);
    Ok(of_each.flatten().map(Pid::as_raw).collect())
}

#[cfg(test)]
mod tests;
