//! What the system does when a terminal is closed.

use std::io;
use std::time::Duration;

use rustix::process::{Pid, Signal};
use tokio::task::spawn_blocking;
use tokio::time::{Instant, sleep};

use super::still_runs::LIST_INTERVAL;
use super::{ProcessGroup, groups_in};

/// Tells everything in the session that `pgid` leads, and waits until nothing is left in it, at most
/// for `limit`. A shell at its prompt ignores `SIGTERM`, but ends with this one and keeps its
/// history.
pub(crate) async fn hang_up(pgid: u32, limit: Duration) {
    let Some(leader) = ProcessGroup::orphan(pgid).map(|group| group.pgid) else {
        return;
    };
    let deadline = Instant::now() + limit;
    let list = || list_groups(leader);
    let Ok(groups) = list().await else {
        return;
    };
    for group in &groups {
        group.send(Signal::HUP);
        // One that is stopped would not see it.
        group.send(Signal::CONT);
    }
    while Instant::now() < deadline && list().await.is_ok_and(|groups| !groups.is_empty()) {
        sleep(LIST_INTERVAL).await;
    }
}

async fn list_groups(leader: Pid) -> io::Result<Vec<ProcessGroup>> {
    let listed = spawn_blocking(move || groups_in(&[leader])).await;
    listed
        .expect("listing the processes does not panic")
        .inspect_err(|error| tracing::warn!(%error, "could not list what runs in a terminal"))
}
