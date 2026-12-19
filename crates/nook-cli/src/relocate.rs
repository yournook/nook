//! `nook project relocate`: re-point a project to a repository that was moved.

use anyhow::Context;
use nook_client::text::{lines, one_line};
use nook_core::paths::NookDir;
use nook_core::project::{self, Registry};

/// Re-points the project called `name` to the repository of the current
/// directory and prints the old and the new Git directory.
pub fn relocate(name: &str) -> anyhow::Result<()> {
    let nook = NookDir::from_home()?;
    let dir = std::env::current_dir().context("could not find the current directory")?;
    let old = Registry::load(&nook)?.find(name)?;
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
