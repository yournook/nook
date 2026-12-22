//! `nook project`: manage the registered projects.

use anyhow::Context;
use clap::Args;
use nook_client as client;
use nook_client::text::{lines, one_line};
use nook_core::paths::NookDir;
use nook_core::project::{self, DisplayName, Registry};
use nook_core::protocol::{Request, Response};

use crate::current_project;

/// Change the name that is shown for the project.
///
/// Nothing else changes: a task that runs goes on, and its logs, worktree,
/// and database stay where they are.
#[derive(Debug, Args)]
pub struct RenameArgs {
    /// The new name. It may be any text without control characters, and
    /// other projects may have the same name.
    name: DisplayName,
}

/// Renames the project of the current directory and prints the old and the
/// new name.
pub fn rename(RenameArgs { name }: RenameArgs) -> anyhow::Result<()> {
    let nook = NookDir::from_home()?;
    let dir = std::env::current_dir().context("could not find the current directory")?;
    let old = Registry::load(&nook)?.resolve(&dir)?;
    let project = project::rename(&nook, &old.name, name)?;
    // Another project may have the new name, which the label tells apart.
    let label = Registry::load(&nook)?.label(&project);
    println!(
        "renamed the project \"{}\" to \"{}\"",
        one_line(old.display_name.as_str()),
        one_line(&label)
    );
    Ok(())
}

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
    let request = Request::RemoveProject {
        project: project.name,
    };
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

/// Use the current repository for a project whose repository was moved.
///
/// Run it in the new place of the repository. The project keeps its names,
/// its tasks, and their logs, and the worktrees of its tasks work again.
#[derive(Debug, Args)]
pub struct RelocateArgs {
    /// The name that is shown for the project, or its internal name if
    /// several have the same.
    project: String,
}

/// Re-points the project called `name` to the repository of the current
/// directory and prints the old and the new Git directory.
pub fn relocate(RelocateArgs { project: name }: RelocateArgs) -> anyhow::Result<()> {
    let nook = NookDir::from_home()?;
    let dir = std::env::current_dir().context("could not find the current directory")?;
    let old = Registry::load(&nook)?.find(&name)?;
    let relocation = project::relocate(&nook, &old.name, &dir)?;
    let new = relocation.project;
    let shown = one_line(new.display_name.as_str());
    let git_dir = one_line(&new.git_dir.to_string_lossy());
    if new == old {
        println!("the project \"{shown}\" already uses {git_dir}");
    } else {
        println!(
            "the project \"{shown}\" now uses {git_dir} instead of {}",
            one_line(&old.git_dir.to_string_lossy())
        );
    }
    if let Some(detail) = relocation.unrepaired {
        eprintln!(
            "git could not repair every worktree of the repository:\n{}",
            lines(&detail)
        );
    }
    Ok(())
}
