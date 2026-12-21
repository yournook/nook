//! `nook` without a command: the live board of the registered projects. It opens in
//! every directory, which only decides the board that is shown first.

use std::path::Path;
use std::process::ExitCode;

use nook_client as client;
use nook_core::Error;
use nook_core::paths::NookDir;
use nook_core::project::{self, ProjectError, Registry};
use nook_tui::Start;

/// Opens the board. It asks nothing and registers nothing.
pub fn open() -> anyhow::Result<ExitCode> {
    let nook = NookDir::from_home()?;
    let registry = Registry::load(&nook)?;
    // A directory that was deleted has no path.
    let start = std::env::current_dir().map_or(Start::Elsewhere, |dir| start_in(&registry, &dir));
    let connection = client::connect(&nook)?;
    nook_tui::run(&nook, &registry, start, connection)?;
    Ok(ExitCode::SUCCESS)
}

/// What `dir` is to nook. A directory that git cannot read is like one without a
/// repository, because the board does not need it.
fn start_in(registry: &Registry, dir: &Path) -> Start {
    match registry.resolve(dir) {
        Ok(project) => Start::Project(project.name),
        Err(Error::Project(ProjectError::ProjectNotRegistered { .. })) => {
            project::worktree_root(dir).map_or(Start::Elsewhere, Start::Unregistered)
        }
        Err(_) => Start::Elsewhere,
    }
}
