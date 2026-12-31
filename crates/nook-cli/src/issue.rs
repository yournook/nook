//! `nook issue`: make tasks of the issues with the label of a project.

mod agree;

use std::time::SystemTime;

use anyhow::bail;
use clap::Subcommand;
use nook_core::service::protocol::{Request, Response};

use nook_client::{self as client, Address};

use crate::status::{issues_text, rows};
use crate::{Here, terminal};

#[derive(Debug, Clone, Copy, Subcommand)]
pub enum IssueCommand {
    /// Read the issues with the label now, and make and drop tasks by them.
    ///
    /// Does once what nook does every minute with `sync = true` under
    /// [github.issues] in nook.toml, also without that setting. An open issue with
    /// the label gets a task if an owner, a member, or a collaborator of the repository
    /// wrote it and no open issue blocks it. A task that has not started is dropped if
    /// its issue was closed or lost the label, and gets the priority that the other labels
    /// of its issue mean unless you set one. `agent` under [github.issues] names the agent
    /// of the new tasks. Prints the tasks that changed, and the issues without a task.
    ///
    /// Nothing is written to GitHub. If GitHub does not answer, or if an issue needs a task and
    /// Git is too old for one, the exit code is 1.
    ///
    /// An issue that somebody else wrote gets a task after `nook issue agree`.
    Sync,
    Agree(agree::AgreeArgs),
}

pub fn run(daemon: &Address, command: IssueCommand) -> anyhow::Result<()> {
    match command {
        IssueCommand::Sync => sync(daemon),
        IssueCommand::Agree(args) => agree::agree(daemon, args),
    }
}

fn sync(daemon: &Address) -> anyhow::Result<()> {
    let mut here = Here::open(daemon)?;
    let request = Request::SyncIssues {
        project: here.name(),
    };
    let (issues, tasks) = match here.connection.request(&request)? {
        Response::IssuesSynced { issues, tasks } => (issues, tasks),
        other => return Err(client::unexpected(other)),
    };
    let now = SystemTime::now();
    let tasks = if tasks.is_empty() {
        "no task changed\n".to_owned()
    } else {
        rows(&tasks.iter().collect::<Vec<_>>(), now)
    };
    terminal::print(&format!("{tasks}\n{}", issues_text(&issues, now)))?;
    if issues.problem.is_some() {
        bail!("not everything could be read");
    }
    if issues.no_tasks.is_some() {
        bail!("no issue can get a task");
    }
    Ok(())
}
