use clap::{Args, Subcommand};
use nook_client::text::one_line;
use nook_client::{Address, Connection, unexpected};
use nook_core::repository::project::ProjectName;
use nook_core::repository::project::group::{GroupId, ProjectGroup};
use nook_core::service::protocol::{Request, Response};
use nook_protocol::lead::LeadOf;
use nook_protocol::text::shell_word;

use crate::session::{self, Below, Left};
use crate::{Here, group, host};

/// Talk with an agent in the current project, or about a group of projects, outside of any task.
///
/// It is the first agent of `nook.toml` that can talk, as if you had started it yourself in the
/// directory of the project: it has your rights, and its own settings and questions protect you.
/// It can use `nook` as you do. Before it approves, rejects, merges, closes, or drops a task, or
/// agrees to an issue, its program asks you, or nook refuses that if it knows of no such question.
///
/// You can leave it with ctrl+g q and come back. The next talk after its end goes on in the same
/// conversation if nook knows how to do that with this kind of agent.
#[derive(Debug, Args)]
pub struct LeadArgs {
    #[command(subcommand)]
    action: Option<LeadCommand>,
    /// Talk with the lead of this group, which works in all of its projects. It is the first agent
    /// of `~/.nook/nook.toml` that can talk.
    #[arg(long, global = true, value_name = "GROUP")]
    group: Option<String>,
}

#[derive(Debug, Subcommand)]
enum LeadCommand {
    /// End the conversation, also if the lead works, so that the next talk begins a new one.
    Clear,
}

pub fn run(daemon: &Address, args: &LeadArgs) -> anyhow::Result<()> {
    if args.action.is_none() {
        session::ensure_terminal()?;
    }
    let lead = match &args.group {
        Some(group) => Lead::of_group(daemon, group)?,
        None => Lead::of_project(Here::open(daemon)?),
    };
    match args.action {
        None => lead.talk(daemon),
        Some(LeadCommand::Clear) => lead.clear(),
    }
}

struct Lead {
    connection: Connection,
    of: LeadOf,
    label: String,
    /// The arguments of `nook` that talk with it.
    command: String,
}

impl Lead {
    fn of_project(here: Here) -> Self {
        Self {
            of: LeadOf::Project(here.name()),
            label: one_line(&here.label),
            command: "lead".to_owned(),
            connection: here.connection,
        }
    }

    fn of_group(daemon: &Address, name: &str) -> anyhow::Result<Self> {
        let mut connection = host::connect(daemon)?;
        let group = ProjectGroup::find(connection.projects(None)?.groups, name)?;
        let label = one_line(group.name.as_str());
        Ok(Self {
            connection,
            command: format!("lead --group={}", shell_word(&label)),
            label,
            of: LeadOf::Group(group.id),
        })
    }

    fn talk(mut self, daemon: &Address) -> anyhow::Result<()> {
        let start = Request::StartLead {
            of: self.of.clone(),
        };
        let at_its_start = match self.connection.request(&start)? {
            Response::LeadStarted { projects } => projects,
            other => return Err(unexpected(other)),
        };
        let again = host::command_for(daemon, &self.command);
        let label = &self.label;
        println!(
            "the lead of {label} gets every key but ctrl+g: ctrl+g q leaves it running, and \
             ctrl+g ctrl+g sends ctrl+g\n\
             `{again}` comes back to it"
        );
        let session = { self.connection }.attach_lead(self.of.clone(), session::window_size())?;
        // Only its last screen says why it ended.
        match session::show(session, Below(None), true)? {
            Left::Detached => {
                println!("left the lead of {label}, which goes on");
                // Before the conversation, its screen would hide this at once.
                if let LeadOf::Group(id) = self.of
                    && let Some(projects) = changed_since(daemon, &id, &at_its_start)
                {
                    println!(
                        "it was started with {projects}; that the group has changed counts from \
                         its next start"
                    );
                }
            }
            Left::Ended(_) => println!("the lead of {label} has ended; `{again}` starts it again"),
        }
        Ok(())
    }

    fn clear(mut self) -> anyhow::Result<()> {
        let label = &self.label;
        match self
            .connection
            .request(&Request::ClearLead { of: self.of })?
        {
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
}

/// The labels of the projects in `at_its_start`, if others are in the group now. The talk itself is
/// over, so it is no error if the daemon or the group is gone.
fn changed_since(daemon: &Address, id: &GroupId, at_its_start: &[ProjectName]) -> Option<String> {
    let list = host::connect(daemon).ok()?.projects(None).ok()?;
    let group = list.groups.into_iter().find(|group| group.id == *id)?;
    (group.projects != at_its_start).then(|| group::labels(&list.projects, at_its_start))
}

#[cfg(test)]
mod tests;
