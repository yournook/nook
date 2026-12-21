//! `nook task message`: print the last message of the agent of a task.

use anyhow::bail;
use clap::builder::TypedValueParser;
use clap::{Args, value_parser};
use nook_client as client;
use nook_client::text::{lines, one_line};
use nook_core::paths::NookDir;
use nook_core::project::Registry;
use nook_core::task::TaskId;

use crate::{current_project, terminal};

/// Print the last message of the agent of a task.
///
/// Nobody can answer an agent that runs without a conversation, so this is where it
/// says what it found. If it left a note for you there, the task needs review, and
/// `nook status` shows the note. `nook task approve` says that you have read it.
///
/// The last message is the end of what the agent printed, at most 16 KiB. Escape
/// sequences are left out. `nook task log 1 agent` prints everything.
#[derive(Debug, Args)]
pub struct MessageArgs {
    /// The ID of the task.
    #[arg(value_parser = value_parser!(u64).try_map(TaskId::try_from))]
    task_id: TaskId,
    /// The number of the run [default: the latest run that has a last message].
    #[arg(long, value_name = "N")]
    run: Option<u32>,
}

/// Prints the last message of the agent of the task `id` of the project of the current
/// directory: of `run`, or else of the latest run that has one.
pub fn message(MessageArgs { task_id: id, run }: MessageArgs) -> anyhow::Result<()> {
    let nook = NookDir::from_home()?;
    let project = current_project(&Registry::load(&nook)?)?.name;
    let details = client::connect(&nook)?.task_details(project, id)?;
    let runs = &details.agent_runs;
    if let Some(run) = run
        && !runs.iter().any(|report| report.run == run)
    {
        let existing: Vec<_> = runs.iter().map(|report| report.run.to_string()).collect();
        bail!(
            "the agent of task {id} has no run {run}; its runs are: {}",
            existing.join(", ")
        );
    }
    let said = runs
        .iter()
        .filter(|report| run.is_none_or(|run| report.run == run))
        .rev()
        .find_map(|report| Some((report.run, report.last_message.as_ref()?)));
    let Some((said_in, message)) = said else {
        let of_run = run.map_or_else(String::new, |run| format!(" in run {run}"));
        bail!(
            "task {id} has no last message{of_run}: an agent has one once it has ended, if it \
             printed something, you did not talk to it, and its log still exists"
        );
    };
    // Beside the message, so that the output is only what the agent said.
    if run.is_none()
        && let Some(last) = runs.last()
        && last.run != said_in
    {
        eprintln!(
            "This is from run {said_in}. Run {} has no last message.",
            last.run
        );
    }
    if message.is_cut {
        let log = details
            .logs
            .iter()
            .find(|log| log.run == said_in && log.name == "agent");
        let log = log.map_or_else(String::new, |log| log.stdout.display().to_string());
        eprintln!("The agent printed more before this: {}", one_line(&log));
    }
    terminal::print(&(lines(&message.text) + "\n"))
}
