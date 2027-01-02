use anyhow::{anyhow, bail};
use nook_protocol::protocol::PROTOCOL_VERSION;

use crate::{Address, Attempt, attempt, probe};

/// Fails if a screen of this nook could not work with the `daemon` now. An update asks the new
/// program before the screen of the old one ends. No daemon is started or stopped.
pub fn ensure_fits(daemon: &Address) -> anyhow::Result<()> {
    match daemon {
        Address::Local(nook) => match probe(nook)? {
            // A daemon without active tasks makes place for that of the program.
            Some(daemon) if daemon.protocol != PROTOCOL_VERSION && daemon.active_tasks > 0 => {
                let active = daemon.active_tasks;
                Err(anyhow!(
                    "the daemon is still the version before, and {active} task(s) or lead(s) are \
                     active"
                ))
            }
            _ => Ok(()),
        },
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
