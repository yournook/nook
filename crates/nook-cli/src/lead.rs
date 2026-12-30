//! `nook lead`: talk with the lead of the current project.

use clap::{Args, Subcommand};
use nook_client::text::one_line;
use nook_client::{Address, unexpected};
use nook_core::service::protocol::{Request, Response};

use crate::session::{self, Left};
use crate::{Here, host};

/// Talk with an agent in the current project, outside of any task.
///
/// It is the first agent of `nook.toml` that can talk, as if you had started it yourself in the
/// directory of the project: it has your rights, and its own settings and questions protect you.
/// It can use `nook` as you do. Before it approves, rejects, merges, closes, or drops a task, or
/// agrees to an issue, its program asks you, or Nook refuses that if it knows of no such question.
///
/// You can leave it with ctrl+g q and come back. The next talk after its end goes on in the same
/// conversation if Nook knows how to do that with this kind of agent.
#[derive(Debug, Args)]
pub struct LeadArgs {
    #[command(subcommand)]
    action: Option<LeadCommand>,
}

#[derive(Debug, Subcommand)]
enum LeadCommand {
    /// End the conversation, also if the lead works, so that the next talk begins a new one.
    Clear,
}

pub fn run(daemon: &Address, args: &LeadArgs) -> anyhow::Result<()> {
    match args.action {
        None => talk(daemon),
        Some(LeadCommand::Clear) => clear(Here::open(daemon)?),
    }
}

/// Starts the lead unless it runs, and shows its terminal until it ends or the user leaves.
fn talk(daemon: &Address) -> anyhow::Result<()> {
    session::ensure_terminal()?;
    let mut here = Here::open(daemon)?;
    let project = here.name();
    let start = Request::StartLead {
        project: project.clone(),
    };
    match here.connection.request(&start)? {
        Response::LeadStarted => {}
        other => return Err(unexpected(other)),
    }
    let again = host::command_for(daemon, "lead");
    let label = one_line(&here.label);
    println!(
        "the lead of {label} gets every key but ctrl+g: ctrl+g q leaves it running, and \
         ctrl+g ctrl+g sends ctrl+g\n\
         `{again}` comes back to it"
    );
    let session = { here.connection }.attach_lead(project, session::window_size())?;
    // Only its last screen says why it ended.
    match session::show(session, true)? {
        Left::Detached => println!("left the lead of {label}, which goes on"),
        Left::Ended(_) => println!("the lead of {label} has ended; `{again}` starts it again"),
    }
    Ok(())
}

fn clear(mut here: Here) -> anyhow::Result<()> {
    let project = here.name();
    let label = one_line(&here.label);
    match here.connection.request(&Request::ClearLead { project })? {
        Response::LeadCleared { was_there: true } => {
            println!("ended the conversation with the lead of {label}; the next one is new");
        }
        Response::LeadCleared { was_there: false } => {
            println!("there is no conversation with the lead of {label}");
        }
        other => return Err(unexpected(other)),
    }
    Ok(())
}

#[cfg(test)]
mod tests;
