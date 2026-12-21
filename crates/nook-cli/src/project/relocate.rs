//! `nook project relocate`: re-point a project to a repository that was moved.

use anyhow::Context;
use clap::Args;
use nook_client::text::{lines, one_line};
use nook_core::paths::NookDir;
use nook_core::project::{self, Registry};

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
