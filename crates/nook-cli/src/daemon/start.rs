//! `nook daemon start`: make sure a daemon runs.

use clap::Args;
use nook_client as client;
use nook_core::paths::NookDir;
use nook_core::protocol::{Request, Response};

/// Make sure a daemon of this version runs, and start one if none does.
#[derive(Debug, Args)]
pub struct StartArgs;

/// Makes sure a daemon of this protocol version runs, and says so.
pub fn start_daemon() -> anyhow::Result<()> {
    let mut connection = client::connect(&NookDir::from_home()?)?;
    let response = connection.request(&Request::Ping)?;
    anyhow::ensure!(
        response == Response::Pong,
        "the daemon answered a ping with {response:?}"
    );
    println!(
        "the nook daemon is running (version {}, protocol {})",
        connection.version, connection.protocol
    );
    Ok(())
}
