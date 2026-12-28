//! `nook project`: manage the registered projects.

mod history;

use anyhow::Context;
use clap::Subcommand;
use clap::builder::NonEmptyStringValueParser;
use nook_client::text::{lines, one_line};
use nook_client::{self as client, Address, Connection};
use nook_core::paths::NookDir;
use nook_core::project::group::{GroupKey, ToGroup};
use nook_core::project::{self, DisplayName, Project, Registry};
use nook_core::protocol::{ProjectKey, Request, Response};
use nook_core::stop::{HOW_TO_START, StoppedBy};

use self::history::HistoryArgs;
use crate::group::say_it_is_gone;
use crate::host;

#[derive(Debug, Subcommand)]
pub enum ProjectCommand {
    /// Change the name that is shown for the project.
    ///
    /// Nothing else changes: a task that runs goes on, and its logs, worktree,
    /// and database stay where they are.
    Rename {
        /// The new name. It may be any text without control characters, and
        /// other projects may have the same name.
        name: DisplayName,
    },
    /// Move a project into a group, which must exist.
    ///
    /// It leaves the group that it was in, because a project is in one group at most. `nook
    /// group add` makes a group.
    Join {
        /// The name of the group.
        group: String,
        /// The name that is shown for the project, or its internal name if
        /// several have the same [default: the project of the current directory].
        project: Option<String>,
    },
    /// Move a project out of its group.
    Leave {
        /// The name that is shown for the project, or its internal name if
        /// several have the same [default: the project of the current directory].
        project: Option<String>,
    },
    /// Remove a project from nook, which only forgets it.
    ///
    /// The repository, its branches, the worktrees, and the tasks stay. Run
    /// `nook init` in the repository to get the project back with its tasks.
    ///
    /// The conversation with its lead ends, and a later one is new. What it said
    /// and changed is kept, and only the copy that it read is deleted.
    ///
    /// It is refused while a task of the project is waiting, queued, active, or
    /// being pushed, and while its lead is in the middle of an answer, which
    /// `nook lead clear` ends.
    Remove {
        /// The name that is shown for the project, or its internal name if
        /// several have the same [default: the project of the current directory].
        project: Option<String>,
    },
    /// Use the current repository for a project whose repository was moved.
    ///
    /// Run it in the new place of the repository. The project keeps its names,
    /// its tasks, and their logs, and the worktrees of its tasks work again.
    Relocate {
        /// The name that is shown for the project, or its internal name if
        /// several have the same.
        project: String,
    },
    /// Stop a project, so that no agent and no gate starts in it.
    ///
    /// A task that runs goes on until its next agent or gate would start, and waits
    /// there. Waiting and queued tasks keep their places. You can read, approve, reject,
    /// and add tasks as before. Other projects are not affected. The stop holds until
    /// `nook project start`, also with the next daemon.
    ///
    /// `nook task stop` is for one task: it ends, and the next one starts. `nook daemon
    /// stop` ends the active tasks of every project, and the next command that needs the
    /// daemon starts it again, and the queued tasks with it.
    ///
    /// Nook stops a project by itself if its Git settings, its hooks, or its default
    /// branch changed while a task ran, because every later task would run with them.
    Stop {
        /// The name that is shown for the project, or its internal name if
        /// several have the same [default: the project of the current directory].
        project: Option<String>,
        /// Why you stop it, for `nook status` and the board.
        #[arg(long, value_name = "TEXT", value_parser = NonEmptyStringValueParser::new())]
        reason: Option<String>,
        /// Interrupt the tasks that run, as `nook task stop` does, and wait until
        /// they have ended.
        #[arg(long)]
        now: bool,
    },
    /// Start a stopped project again. Its tasks go on in the order of the queue.
    ///
    /// Only a person can do this, no agent. `nook daemon start` is for the process of
    /// Nook itself, and a stopped project stays stopped with it.
    Start {
        /// The name that is shown for the project, or its internal name if
        /// several have the same [default: the project of the current directory].
        project: Option<String>,
    },
    /// Let Nook retry the tasks of a project by itself again.
    ///
    /// When 5 automatic retries of a project fail in a row, of any of its tasks, the cause is
    /// probably none of the tasks, so Nook stops retrying them by itself. The project goes on,
    /// and `nook task retry` still retries one task. Once what is broken works again, use this
    /// command: the count begins anew, and each task that has retries left is retried.
    ///
    /// Only a person can do this, no agent.
    AllowRetries {
        /// The name that is shown for the project, or its internal name if
        /// several have the same [default: the project of the current directory].
        project: Option<String>,
    },
    History(HistoryArgs),
}

pub fn run(daemon: &Address, command: ProjectCommand) -> anyhow::Result<()> {
    match command {
        ProjectCommand::Stop {
            project,
            reason,
            now,
        } => stop(daemon, project, reason, now),
        ProjectCommand::Start { project } => start(daemon, project),
        ProjectCommand::AllowRetries { project } => allow_retries(daemon, project),
        ProjectCommand::History(args) => history::history(daemon, args),
        ProjectCommand::Rename { name } => rename(daemon, name),
        ProjectCommand::Join { group, project } => {
            let group = ToGroup::Existing(GroupKey::Name(group));
            move_to(daemon, project, group)
        }
        ProjectCommand::Leave { project } => move_to(daemon, project, ToGroup::None),
        ProjectCommand::Remove { project } => remove(daemon, project),
        ProjectCommand::Relocate { project } => relocate(&project),
    }
}

/// Renames the project of the current directory and prints the old and the
/// new name.
fn rename(daemon: &Address, name: DisplayName) -> anyhow::Result<()> {
    let (mut connection, old) = named_or_current(daemon, None)?;
    let request = Request::RenameProject {
        project: old.name,
        name,
    };
    let renamed = match connection.request(&request)? {
        Response::Project(project) => project,
        other => return Err(client::unexpected(other)),
    };
    // Another project may have the new name, which the label tells apart.
    println!(
        "renamed the project \"{}\" to \"{}\"",
        one_line(old.display_name.as_str()),
        one_line(&renamed.label)
    );
    Ok(())
}

/// A connection to `daemon`, and the project called `name` or the one of the current
/// directory.
fn named_or_current(
    daemon: &Address,
    name: Option<String>,
) -> anyhow::Result<(Connection, Project)> {
    let mut connection = host::connect(daemon)?;
    let key = match name {
        Some(name) => ProjectKey::Name(name),
        None => ProjectKey::Dir(host::dir_there(daemon, &mut connection)?),
    };
    let project = connection.find_project(key)?.project;
    Ok((connection, project))
}

/// Stops the project called `name`, or the one of the current directory.
fn stop(
    daemon: &Address,
    name: Option<String>,
    reason: Option<String>,
    now: bool,
) -> anyhow::Result<()> {
    let (mut connection, project) = named_or_current(daemon, name)?;
    let request = Request::StopProject {
        project: project.name,
        reason,
        now,
    };
    let stop = match connection.request(&request)? {
        Response::ProjectStop { stop: Some(stop) } => stop,
        other => return Err(client::unexpected(other)),
    };
    println!(
        "stopped the project \"{}\", {}",
        one_line(project.display_name.as_str()),
        host::commands_in(daemon, HOW_TO_START)
    );
    if stop.by == StoppedBy::Nook {
        println!("it was stopped already: {}", one_line(&stop.to_string()));
    }
    Ok(())
}

/// Starts the project called `name`, or the one of the current directory.
fn start(daemon: &Address, name: Option<String>) -> anyhow::Result<()> {
    let (mut connection, project) = named_or_current(daemon, name)?;
    let request = Request::StartProject {
        project: project.name,
    };
    match connection.request(&request)? {
        Response::ProjectStop { stop: None } => {}
        other => return Err(client::unexpected(other)),
    }
    println!(
        "started the project \"{}\"",
        one_line(project.display_name.as_str())
    );
    Ok(())
}

/// Allows the automatic retries of the project called `name`, or of the one of the current
/// directory.
fn allow_retries(daemon: &Address, name: Option<String>) -> anyhow::Result<()> {
    let (mut connection, project) = named_or_current(daemon, name)?;
    let request = Request::AllowRetries {
        project: project.name,
    };
    match connection.request(&request)? {
        Response::RetryStop { stop: None } => {}
        other => return Err(client::unexpected(other)),
    }
    println!(
        "allowed the automatic retries of the project \"{}\"",
        one_line(project.display_name.as_str())
    );
    Ok(())
}

/// Removes the project called `name`, or the one of the current directory, and
/// says how to get it back.
fn remove(daemon: &Address, name: Option<String>) -> anyhow::Result<()> {
    let (mut connection, project) = named_or_current(daemon, name)?;
    let request = Request::RemoveProject {
        project: project.name,
    };
    let removed_group = match connection.request(&request)? {
        Response::ProjectRemoved { removed_group } => removed_group,
        other => return Err(client::unexpected(other)),
    };
    println!(
        "removed the project \"{}\"\n\
         Its repository {} and its tasks are kept. To get it back, run {} there.",
        one_line(project.display_name.as_str()),
        one_line(&project.git_dir.to_string_lossy()),
        host::commands_in(daemon, "`nook init`")
    );
    if let Some(group) = &removed_group {
        say_it_is_gone(group);
    }
    Ok(())
}

/// Moves the project called `name`, or the one of the current directory, into a group or out
/// of its group.
fn move_to(daemon: &Address, name: Option<String>, to: ToGroup) -> anyhow::Result<()> {
    let (mut connection, project) = named_or_current(daemon, name)?;
    let request = Request::ArrangeProject {
        project: project.name,
        name: None,
        group: Some(to),
    };
    let moved = match connection.request(&request)? {
        Response::ProjectArranged(moved) => moved,
        other => return Err(client::unexpected(other)),
    };
    let label = one_line(&moved.listed.label);
    match &moved.group {
        Some(group) => println!(
            "the project \"{label}\" is in the group \"{}\"",
            one_line(group.as_str())
        ),
        None => println!("the project \"{label}\" is in no group"),
    }
    if let Some(group) = &moved.removed_group {
        say_it_is_gone(group);
    }
    Ok(())
}

/// Re-points the project called `name` to the repository of the current
/// directory and prints the old and the new Git directory.
fn relocate(name: &str) -> anyhow::Result<()> {
    let nook = NookDir::from_home()?;
    let dir = std::env::current_dir().context("could not find the current directory")?;
    let old = Registry::load(&nook)?.find(name)?;
    let relocation = project::relocate(&nook, &old.name, &dir)?;
    client::tell_projects_changed(&nook);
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
