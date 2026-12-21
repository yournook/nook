//! `nook task diff`: print what a task changed.

use anyhow::bail;
use clap::builder::TypedValueParser;
use clap::{Args, value_parser};
use nook_client as client;
use nook_core::paths::NookDir;
use nook_core::project::Registry;
use nook_core::task::TaskId;

use super::open;
use crate::terminal::{self, Copier};
use crate::{current_project, status};

/// Print what a task changed, as a patch against its base commit.
///
/// This is the diff that the checks get as `NOOK_DIFF`. It exists once the
/// agent has exited with code 0 and its changes are committed.
///
/// If the output is a terminal, control characters are shown escaped.
/// Otherwise `git apply` accepts it on the base commit.
#[derive(Debug, Args)]
pub struct DiffArgs {
    /// The ID of the task.
    #[arg(value_parser = value_parser!(u64).try_map(TaskId::try_from))]
    task_id: TaskId,
    /// Print the changed files with their line counts instead.
    #[arg(long)]
    stat: bool,
}

/// Prints the diff of the task `id` of the project of the current directory, or
/// with `stat` its changed files.
pub fn diff(DiffArgs { task_id: id, stat }: DiffArgs) -> anyhow::Result<()> {
    let nook = NookDir::from_home()?;
    let project = current_project(&Registry::load(&nook)?)?.name;
    let details = client::connect(&nook)?.task_details(project.clone(), id)?;
    let Some(summary) = details.diff else {
        bail!(
            "task {id} is {} and has no diff; Nook records it after the agent has exited with code 0",
            details.task.state
        );
    };
    if stat {
        return terminal::print(&status::changes(&summary));
    }
    let file = open(&nook.task_diff(&project, id))?;
    let mut copier = Copier::new();
    if copier.copy(file)?.is_break() {
        return Ok(());
    }
    copier.finish()
}
