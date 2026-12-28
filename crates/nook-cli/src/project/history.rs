//! `nook project history`: print when and why a project was stopped and started.

use clap::Args;
use nook_client::history::of_project;
use nook_client::{Address, unexpected};
use nook_core::project_history::ProjectHistory;
use nook_core::protocol::{Request, Response};

use super::named_or_current;
use crate::{history, status, terminal};

/// Print when and why a project was stopped and started again.
///
/// One line for each time that you or Nook stopped the project, that you started it,
/// and that its automatic retries were stopped and allowed again, the oldest first.
/// `nook status` shows whether the project is stopped now.
///
/// The times are those of this machine. A line with the day comes first if that is
/// not today, and again each time that the day changes. Only the last 200 entries
/// are shown.
#[derive(Debug, Args)]
pub struct HistoryArgs {
    /// The name that is shown for the project, or its internal name if
    /// several have the same [default: the project of the current directory].
    project: Option<String>,
    /// Print JSON for scripts instead of text.
    #[arg(long)]
    json: bool,
}

/// Prints the history of the project.
pub fn history(daemon: &Address, args: HistoryArgs) -> anyhow::Result<()> {
    let (mut connection, project) = named_or_current(daemon, args.project)?;
    let request = Request::ShowProjectHistory {
        project: project.name.clone(),
    };
    let history: ProjectHistory = match connection.request(&request)? {
        Response::ProjectHistory(history) => history,
        other => return Err(unexpected(other)),
    };
    if args.json {
        return terminal::print(&status::to_json(&project, &history)?);
    }
    let name = project.display_name.as_str();
    history::print(|now, room| of_project(name, &history, now, room))
}
