use std::thread::sleep;
use std::time::{Duration, Instant};

use anyhow::{bail, ensure};
use nook_protocol::paths::NookDir;
use nook_protocol::protocol::PROTOCOL_VERSION;

use crate::{Address, Attempt, LockHolder, POLL_INTERVAL, START_TIMEOUT, attempt, probe};

/// Fails if a screen of this nook could not work with the `daemon` now. An update asks the new
/// program before the screen of the old one ends. No daemon is started or stopped.
pub fn ensure_fits(daemon: &Address) -> anyhow::Result<()> {
    match daemon {
        Address::Local(nook) => ensure_fits_within(nook, START_TIMEOUT),
        Address::Ssh(host) => match attempt(daemon)? {
            Attempt::OtherVersion {
                daemon_protocol, ..
            } => bail!(
                "the daemon on {host} speaks protocol {daemon_protocol}, and this nook speaks \
                 protocol {PROTOCOL_VERSION}. Update nook on {host} too: run `nook self update` \
                 there."
            ),
            Attempt::Ready(_) | Attempt::NotRunning | Attempt::Stopping => Ok(()),
        },
    }
}

/// The `limit` is for a daemon that is starting or stopping. Only once it answers, or is gone, can
/// it be known whether the program can work with it.
fn ensure_fits_within(nook: &NookDir, limit: Duration) -> anyhow::Result<()> {
    let deadline = Instant::now() + limit;
    loop {
        if let Some(daemon) = probe(nook)? {
            let active = daemon.active_tasks;
            // A daemon without active tasks makes place for that of the program.
            ensure!(
                daemon.protocol == PROTOCOL_VERSION || active == 0,
                "the daemon is still the version before, and {active} task(s), lead(s), or terminal(s) are \
                 active"
            );
            return Ok(());
        }
        if LockHolder::find(nook)? == LockHolder::Nobody {
            return Ok(());
        }
        ensure!(Instant::now() < deadline, "the daemon is still starting");
        sleep(POLL_INTERVAL);
    }
}

#[cfg(test)]
mod tests;
