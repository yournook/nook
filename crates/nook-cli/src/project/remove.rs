//! `nook project remove`: make nook forget a project.

use clap::Args;
use nook_client as client;
use nook_client::text::one_line;
use nook_core::paths::NookDir;
use nook_core::project::Registry;
use nook_core::protocol::{RemoveProject, Request, Response};

use crate::current_project;

/// Remove a project from nook, which only forgets it.
///
/// The repository, its branches, the worktrees, and everything under ~/.nook
/// stay. Run `nook init` in the repository to get the project back with its
/// tasks.
///
/// It is refused while a task of the project is queued, active, or being
/// pushed.
#[derive(Debug, Args)]
pub struct RemoveArgs {
    /// The name that is shown for the project, or its internal name if
    /// several have the same [default: the project of the current directory].
    project: Option<String>,
}

/// Removes the project called `name`, or the one of the current directory, and
/// says how to get it back.
pub fn remove(RemoveArgs { project: name }: RemoveArgs) -> anyhow::Result<()> {
    let nook = NookDir::from_home()?;
    let registry = Registry::load(&nook)?;
    let project = match name {
        Some(name) => registry.find(&name)?,
        None => current_project(&registry)?,
    };
    let request = Request::RemoveProject(RemoveProject {
        project: project.name,
    });
    match client::connect(&nook)?.request(&request)? {
        Response::ProjectRemoved => {}
        other => return Err(client::unexpected(other)),
    }
    println!(
        "removed the project \"{}\"\n\
         Its repository {} and its tasks are kept. To get it back, run `nook init` there.",
        one_line(project.display_name.as_str()),
        one_line(&project.git_dir.to_string_lossy())
    );
    Ok(())
}
