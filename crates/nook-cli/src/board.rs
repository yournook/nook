//! `nook` without a command. It opens in every directory, which only decides the board that is
//! shown first.

use std::os::unix::process::CommandExt as _;
use std::process::{Command, ExitCode};

use nook_client::{Address, data_dir};
use nook_tui::Again;

use crate::host;

/// An update starts the new program with `open_at`, where the one before has ended.
pub fn open(daemon: &Address, open_at: Option<&str>) -> anyhow::Result<ExitCode> {
    let nook = data_dir::own()?;
    let mut connection = host::connect(daemon)?;
    // A directory that was deleted has no path, and the board does not need one.
    let dir = host::dir_there(daemon, &mut connection).ok();
    let projects = connection.projects(dir)?;
    let again = nook_tui::run(&nook, daemon, projects, connection, open_at)?;
    match again {
        Some(again) => Err(start_again(daemon, &again)),
        None => Ok(ExitCode::SUCCESS),
    }
}

/// The new program takes the place of this process, so the shell sees no end. Returns only why that
/// failed.
fn start_again(daemon: &Address, again: &Again) -> anyhow::Error {
    let mut nook = Command::new(&again.program);
    if let Address::Ssh(host) = daemon {
        nook.arg(format!("--host={host}"));
    }
    let error = nook.arg(format!("--open-at={}", again.open_at)).exec();
    let program = again.program.display();
    anyhow::Error::new(error).context(format!(
        "nook is updated, but {program} could not be started. Run `nook` again"
    ))
}
