//! `nook task attach`: talk to the agent of a task.

use clap::builder::TypedValueParser;
use clap::{Args, value_parser};
use nook_client as client;
use nook_core::paths::NookDir;
use nook_core::project::Registry;
use nook_core::task::TaskId;

use crate::{current_project, session};

/// Talk to the agent of a task that runs interactively.
///
/// `nook run --interactive` starts one, and so does a conversation in the
/// terminal UI.
///
/// Shows the terminal of the agent as it is now. Several terminals can be
/// attached to one task. All show the same, each can type, and the agent gets
/// the window size of the one that was attached or resized last.
///
/// Every key goes to the agent, except ctrl+g: ctrl+g and then q leaves the
/// agent running, and ctrl+g twice sends ctrl+g. If the
/// agent has not started yet, waits until it does.
#[derive(Debug, Args)]
pub struct AttachArgs {
    /// The ID of the task.
    #[arg(value_parser = value_parser!(u64).try_map(TaskId::try_from))]
    task_id: TaskId,
}

/// Lets the user talk to the agent of the task `id` of the project of the current
/// directory.
pub fn attach(AttachArgs { task_id: id }: AttachArgs) -> anyhow::Result<()> {
    session::ensure_terminal()?;
    let nook = NookDir::from_home()?;
    let project = current_project(&Registry::load(&nook)?)?.name;
    session::attach(&nook, client::connect(&nook)?, project, id)
}
