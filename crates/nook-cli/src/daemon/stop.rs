//! `nook daemon stop`: stop the daemon.

use clap::Args;
use nook_client as client;
use nook_core::paths::NookDir;

/// Stop the daemon and wait until it has stopped.
///
/// Active tasks are stopped and end in an error. Queued tasks stay queued
/// and start with the next daemon. Also stops a daemon of another version.
#[derive(Debug, Args)]
pub struct StopArgs;

/// Stops the daemon if one runs, and says whether one did.
pub fn stop_daemon() -> anyhow::Result<()> {
    if client::stop_daemon(&NookDir::from_home()?)? {
        println!("stopped the nook daemon");
    } else {
        println!("no nook daemon was running");
    }
    Ok(())
}
