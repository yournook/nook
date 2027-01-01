use clap::Subcommand;
use nook_client::text::one_line;
use nook_client::{self as client, Address, Connection};
use nook_core::repository::project::ProjectName;
use nook_core::repository::project::group::{GroupKey, GroupName, ProjectGroup};
use nook_core::service::protocol::{ChangedGroup, ListedProject, ProjectKey, Request, Response};

use crate::host;

/// What is said if there is no group.
const NONE: &str = "no group yet; to make one, run `nook group add <NAME>` in a project";

#[derive(Debug, Subcommand)]
pub enum GroupCommand {
    /// Make a group and put projects into it.
    ///
    /// A project is in one group at most, so it leaves the group that it was in. Nothing
    /// else changes for it or for its tasks.
    Add {
        /// The name of the group. It may be any text without control characters that does
        /// not look like the name of another group.
        name: GroupName,
        /// The names that are shown for the projects, or their internal names if several have
        /// the same [default: the project of the current directory].
        #[arg(value_name = "PROJECT")]
        projects: Vec<String>,
    },
    /// Change the name of a group. Its projects stay in it.
    Rename {
        /// The name that the group has.
        group: String,
        /// The new name.
        name: GroupName,
    },
    /// Remove a group, but not its projects.
    ///
    /// Its projects, their tasks, and their worktrees stay. The projects are in no group then.
    /// The conversation with the lead of the group ends. While that lead is working, the group
    /// cannot be removed.
    Remove {
        /// The name of the group.
        group: String,
    },
    /// List the groups and their projects.
    List,
}

pub fn run(daemon: &Address, command: GroupCommand) -> anyhow::Result<()> {
    match command {
        GroupCommand::Add { name, projects } => add(daemon, name, projects),
        GroupCommand::Rename { group, name } => rename(daemon, group, name),
        GroupCommand::Remove { group } => remove(daemon, group),
        GroupCommand::List => list(daemon),
    }
}

fn add(daemon: &Address, name: GroupName, projects: Vec<String>) -> anyhow::Result<()> {
    let mut connection = host::connect(daemon)?;
    let mut keys: Vec<_> = projects.into_iter().map(ProjectKey::Name).collect();
    if keys.is_empty() {
        keys.push(ProjectKey::Dir(host::dir_there(daemon, &mut connection)?));
    }
    let found: Vec<_> = { keys.into_iter() }
        .map(|key| Ok(connection.find_project(key)?.project.name))
        .collect::<anyhow::Result<_>>()?;
    let request = Request::AddGroup {
        name,
        projects: found,
    };
    let made = change(&mut connection, &request)?;
    let holds = names(&mut connection, &made.group)?;
    println!("made the group \"{}\" of {holds}", shown(&made.group.name));
    for gone in &made.removed_groups {
        say_it_is_gone(gone);
    }
    Ok(())
}

fn rename(daemon: &Address, group: String, name: GroupName) -> anyhow::Result<()> {
    let group = GroupKey::Name(group);
    let request = Request::RenameGroup { group, name };
    let renamed = change(&mut host::connect(daemon)?, &request)?;
    let old = renamed.old_name.as_ref().unwrap_or(&renamed.group.name);
    println!(
        "renamed the group \"{}\" to \"{}\"",
        shown(old),
        shown(&renamed.group.name)
    );
    Ok(())
}

fn remove(daemon: &Address, group: String) -> anyhow::Result<()> {
    let mut connection = host::connect(daemon)?;
    let group = GroupKey::Name(group);
    let removed = change(&mut connection, &Request::RemoveGroup { group })?;
    println!(
        "removed the group \"{}\"\nIts projects are kept with their tasks, and are in no group \
         now: {}",
        shown(&removed.group.name),
        names(&mut connection, &removed.group)?
    );
    Ok(())
}

fn list(daemon: &Address) -> anyhow::Result<()> {
    let list = host::connect(daemon)?.projects(None)?;
    for group in &list.groups {
        let holds = labels(&list.projects, &group.projects);
        println!("{}: {holds}", shown(&group.name));
    }
    if list.groups.is_empty() {
        println!("{}", host::commands_in(daemon, NONE));
    }
    Ok(())
}

fn change(connection: &mut Connection, request: &Request) -> anyhow::Result<ChangedGroup> {
    match connection.request(request)? {
        Response::GroupChanged(changed) => Ok(changed),
        other => Err(client::unexpected(other)),
    }
}

fn names(connection: &mut Connection, group: &ProjectGroup) -> anyhow::Result<String> {
    let list = connection.projects(None)?;
    Ok(labels(&list.projects, &group.projects))
}

pub fn labels(all: &[ListedProject], of: &[ProjectName]) -> String {
    let listed = all.iter().filter(|it| of.contains(&it.project.name));
    let labels: Vec<_> = listed.map(|it| one_line(&it.label)).collect();
    labels.join(", ")
}

fn shown(name: &GroupName) -> String {
    one_line(name.as_str())
}

/// Says that the last project of the group `name` left it.
pub fn say_it_is_gone(name: &GroupName) {
    println!(
        "removed the group \"{}\", which has no project left",
        shown(name)
    );
}
