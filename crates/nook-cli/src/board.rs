//! `nook` without a command: the live board of the registered projects. It opens in
//! every directory, which only decides the board that is shown first.

use std::process::ExitCode;

use nook_client::Address;
use nook_core::system::paths::NookDir;

use crate::host;

/// Opens the board of `daemon`. It registers nothing.
pub fn open(daemon: &Address) -> anyhow::Result<ExitCode> {
    let nook = NookDir::from_home()?;
    let mut connection = host::connect(daemon)?;
    // A directory that was deleted has no path, and the board does not need one.
    let dir = host::dir_there(daemon, &mut connection).ok();
    let projects = connection.projects(dir)?;
    nook_tui::run(&nook, crate::ui::old_place, daemon, projects, connection)?;
    Ok(ExitCode::SUCCESS)
}
