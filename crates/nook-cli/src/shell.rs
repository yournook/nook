use clap::Args;
use nook_client::text::one_line;
use nook_client::{Address, unexpected};
use nook_core::records::task::TaskId;
use nook_core::service::protocol::{Request, Response};
use nook_protocol::open_terminal::{TerminalOf, agent_works_too};

use crate::session::{self, Left};
use crate::{Here, host};

/// Open a terminal in the worktree of a task, or in the clone of the current project.
///
/// Your login shell runs in it, on the machine of the project. It has nothing of an agent: neither
/// its environment nor its limits. Only you can open it and see what is in it, not an agent or a
/// lead.
///
/// You can leave it with ctrl+g q, and what runs in it goes on. The same command comes back to it.
/// What you change and commit in the worktree of a task is work by hand, which `nook task recheck`
/// checks.
#[derive(Debug, Args)]
pub struct TerminalArgs {
    /// The task whose worktree it is. Without one, it is the clone of the current project.
    task_id: Option<TaskId>,
    /// End the shell and everything that runs in it.
    #[arg(long)]
    close: bool,
}

pub fn run(daemon: &Address, args: &TerminalArgs) -> anyhow::Result<()> {
    if !args.close {
        session::ensure_terminal()?;
    }
    let here = Here::open(daemon)?;
    let of = TerminalOf {
        project: here.name(),
        task: args.task_id,
    };
    let what = match args.task_id {
        Some(task) => format!("the terminal of task {task}"),
        None => format!("the terminal of {}", one_line(&here.label)),
    };
    if args.close {
        close(here, of, &what)
    } else {
        open(here, of, &what)
    }
}

fn open(mut here: Here, of: TerminalOf, what: &str) -> anyhow::Result<()> {
    let request = Request::OpenTerminal {
        of: of.clone(),
        device: None,
    };
    let opened = match here.connection.request(&request)? {
        Response::TerminalOpened(opened) => opened,
        other => return Err(unexpected(other)),
    };
    let arguments = match of.task {
        Some(task) => format!("terminal {task}"),
        None => "terminal".to_owned(),
    };
    let again = host::command_for(&here.daemon, &arguments);
    println!(
        "{what} gets every key but ctrl+g: ctrl+g q leaves it open, and ctrl+g ctrl+g sends \
         ctrl+g\n\
         `{again}` comes back to it, and `{again} --close` ends it"
    );
    if opened.agent_works {
        println!("{}", agent_works_too());
    }
    let session = { here.connection }.attach_terminal(of, session::window_size())?;
    match session::show(session, false)? {
        Left::Detached => println!("left {what}, which stays open"),
        Left::Ended(_) => println!("{what} is closed"),
    }
    Ok(())
}

fn close(mut here: Here, of: TerminalOf, what: &str) -> anyhow::Result<()> {
    match here.connection.request(&Request::CloseTerminal { of })? {
        Response::TerminalClosed { was_open: true } => println!("{what} is closed"),
        Response::TerminalClosed { was_open: false } => println!("{what} was not open"),
        other => return Err(unexpected(other)),
    }
    Ok(())
}
