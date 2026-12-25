//! `nook` without a command: the live board of the registered projects. It opens in
//! every directory, which only decides the board that is shown first.

use std::process::ExitCode;

use nook_client as client;
use nook_core::paths::NookDir;

use crate::current_dir;

/// Opens the board. It asks nothing and registers nothing.
pub fn open() -> anyhow::Result<ExitCode> {
    let nook = NookDir::from_home()?;
    let mut connection = client::connect(&nook)?;
    // A directory that was deleted has no path, and the board does not need one.
    let projects = connection.projects(current_dir().ok())?;
    nook_tui::run(&nook, projects, connection)?;
    Ok(ExitCode::SUCCESS)
}
