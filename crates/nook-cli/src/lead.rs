//! `nook lead`: talk with the lead of the current project, and look after the conversations.

use std::fmt::Write as _;

use anyhow::{Context, bail};
use clap::{Args, Subcommand};
use nook_client::text::one_line;
use nook_client::{self as client, Address, Attempt, Connection, unexpected};
use nook_core::project::ProjectName;
use nook_core::protocol::{
    ClearedLead, Lead, LeadChange, LeadState, LeadStatus, LeadTask, Request, Response,
};
use serde::Serialize;

use crate::session::{self, Left};
use crate::status::{JSON_VERSION, table};
use crate::terminal::{self, Copier};
use crate::{Here, host};

/// How many changes of the lead are listed, the last ones. `nook lead status --json` has all.
const CHANGES: usize = 3;

/// How many tasks of the lead are listed, the last ones. `nook lead status --json` has all.
const TASKS: usize = 10;

/// The paths of a change in which Claude Code can have kept an answer of the person. The first one is
/// the directory if the repository has none.
const ANSWERS: [&str; 2] = [".claude/", ".claude/settings.local.json"];

/// How many digits of a commit are shown.
const SHORT: usize = 12;

/// Talk with the lead of the current project, outside of any task.
///
/// The lead is an agent that answers questions about the project. It is given a copy of the
/// default branch to read, without what you have not committed and without other branches.
/// It changes nothing: what it writes there is taken away, kept, and shown to you.
///
/// Ask it for a task, and it adds one to the queue of the project without another question.
/// `nook lead status` names the tasks that it has made, and `nook task drop` cancels one.
///
/// You can leave it with ctrl+g q and come back. If nobody is there for 10 minutes and it
/// is not in the middle of an answer, its program ends, and the next talk goes on in the
/// same conversation.
#[derive(Debug, Args)]
#[command(args_conflicts_with_subcommands = true)]
pub struct LeadArgs {
    #[command(subcommand)]
    action: Option<LeadCommand>,
}

#[derive(Debug, Subcommand)]
pub enum LeadCommand {
    /// End the conversation, also if the lead works, so that the next talk begins a new one.
    ///
    /// The old one is kept, and `nook lead log` prints it.
    Clear,
    /// Print what was on the screen in a conversation.
    ///
    /// If the output is a terminal, control characters are shown escaped, because the text comes
    /// from the agent. Otherwise every byte is printed as it is, for example into a pager:
    /// `nook lead log 2 | less -R`.
    Log {
        /// The number of the conversation [default: the last one].
        conversation: Option<u32>,
    },
    /// List the conversations with the lead of the current project.
    List,
    /// Show how the leads of all projects stand.
    Status {
        /// Print one JSON object.
        #[arg(long)]
        json: bool,
    },
}

pub fn run(daemon: &Address, args: &LeadArgs) -> anyhow::Result<()> {
    match &args.action {
        None => {
            session::ensure_terminal()?;
            talk(Here::open(daemon)?)
        }
        Some(LeadCommand::Clear) => clear(Here::open(daemon)?),
        Some(LeadCommand::Log { conversation }) => log(&mut Here::open(daemon)?, *conversation),
        Some(LeadCommand::List) => list(&mut Here::open(daemon)?),
        Some(LeadCommand::Status { json }) => {
            let leads = leads(&mut host::connect(daemon)?)?;
            let text = if *json {
                to_json(&leads)?
            } else {
                Shown::new(daemon, "").status(&leads)
            };
            terminal::print(&text)
        }
    }
}

/// Starts the lead unless it runs, and shows its terminal until it ends or the user leaves.
fn talk(mut here: Here) -> anyhow::Result<()> {
    let project = here.name();
    let shown = Shown::new(&here.daemon, &here.label);
    // The first talk makes the copy, which can take a while in a large repository.
    terminal::print(&format!("going to {}\n", shown.lead()))?;
    let start = Request::StartLead {
        project: project.clone(),
    };
    let lead = lead_of(&mut here.connection, &start)?;
    terminal::print(&shown.opening(&lead))?;
    let attached = here
        .connection
        .attach_lead(project.clone(), session::window_size());
    let left = attached.and_then(session::show);
    // Also after a failure, because the program can have ended before anybody was attached.
    let is_detached = matches!(left, Ok(Left::Detached));
    let now = now(&here.daemon, project.clone());
    let made = tasks_of(&here.daemon, project, lead.conversation);
    let text = shown.parting(&lead, is_detached, now) + &shown.new_tasks(&lead, made);
    terminal::print(&text)?;
    left.map(drop)
}

/// The tasks that the lead has made in this `conversation`, also if that is over by now. `None` if
/// nobody can tell.
fn tasks_of(daemon: &Address, project: ProjectName, conversation: u32) -> Option<Vec<LeadTask>> {
    let request = Request::ListLeadTasks {
        project,
        conversation,
    };
    let Ok(Attempt::Ready(mut connection)) = client::attempt(daemon) else {
        return None;
    };
    match connection.request(&request) {
        Ok(Response::LeadTasks { tasks }) => Some(tasks),
        _ => None,
    }
}

/// The lead as it is now, or `None` if the daemon does not run anymore.
fn now(daemon: &Address, project: ProjectName) -> anyhow::Result<Option<Lead>> {
    // Not `connect`, which would start a daemon if this one has stopped.
    match client::attempt(daemon)? {
        Attempt::Ready(mut connection) => {
            lead_of(&mut connection, &Request::ShowLead { project }).map(Some)
        }
        _ => Ok(None),
    }
}

fn lead_of(connection: &mut Connection, request: &Request) -> anyhow::Result<Lead> {
    match connection.request(request)? {
        Response::Lead(lead) => Ok(lead),
        other => Err(unexpected(other)),
    }
}

fn leads(connection: &mut Connection) -> anyhow::Result<Vec<LeadStatus>> {
    match connection.request(&Request::ListLeads)? {
        Response::Leads { leads } => Ok(leads),
        other => Err(unexpected(other)),
    }
}

fn clear(mut here: Here) -> anyhow::Result<()> {
    let project = here.name();
    match here.connection.request(&Request::ClearLead { project })? {
        Response::LeadCleared(cleared) => {
            terminal::print(&Shown::new(&here.daemon, &here.label).cleared(&cleared))
        }
        other => Err(unexpected(other)),
    }
}

fn log(here: &mut Here, conversation: Option<u32>) -> anyhow::Result<()> {
    let project = here.name();
    let mut copier = Copier::new();
    let text = here.connection.read_lead_log(project, conversation)?;
    if copier.copy(text)?.is_break() {
        return Ok(());
    }
    copier.finish()
}

fn list(here: &mut Here) -> anyhow::Result<()> {
    let project = here.name();
    let leads = leads(&mut here.connection)?;
    let mut leads = leads.into_iter();
    let status = leads.find(|lead| lead.project == project);
    let status = status.context("the project was removed just now")?;
    if let Some(error) = status.error {
        bail!("{error}");
    }
    terminal::print(&Shown::new(&here.daemon, &here.label).conversations(&status))
}

/// What a person reads about a lead.
struct Shown<'a> {
    daemon: &'a Address,
    /// What people call the project.
    label: String,
}

impl<'a> Shown<'a> {
    fn new(daemon: &'a Address, label: &str) -> Self {
        Self {
            daemon,
            label: one_line(label),
        }
    }

    fn lead(&self) -> String {
        format!("the lead of {}", self.label)
    }

    /// How the user calls `nook lead` with `arguments`, in backticks.
    fn command(&self, arguments: &str) -> String {
        let command = host::command_for(self.daemon, &format!("lead {arguments}"));
        format!("`{}`", command.trim_end())
    }

    /// What is said before the session of `lead` is shown.
    fn opening(&self, lead: &Lead) -> String {
        let mut text = format!(
            "{} is the agent {:?}, and changes nothing: what it writes is taken away and kept\n{}\n",
            self.lead(),
            lead.agent,
            reads(lead)
        );
        if lead.can_make_tasks {
            text += "ask it for a task, and it adds one to the queue\n";
        }
        text += &sentences(&lead.said);
        text += &self.changes(&lead.changes);
        text += &self.tasks(&lead.tasks);
        let _ = writeln!(
            text,
            "it gets every key but ctrl+g: ctrl+g q leaves it, and ctrl+g ctrl+g sends ctrl+g\n\
             {} comes back to it",
            self.command("")
        );
        text
    }

    /// What is said after that. The user has left if it `is_detached`, or else the session has
    /// ended. `now` is the lead then, and `before` was the one that they went to.
    fn parting(
        &self,
        before: &Lead,
        is_detached: bool,
        now: anyhow::Result<Option<Lead>>,
    ) -> String {
        let (lead, again) = (self.lead(), self.command(""));
        let head = if is_detached {
            format!("left {lead}")
        } else {
            "the session has ended".to_owned()
        };
        let now = match now {
            Ok(Some(now)) => now,
            Ok(None) => return format!("{head}; the daemon has stopped\n"),
            Err(error) => return format!("{head}; {}\n", one_line(&format!("{error:#}"))),
        };
        if now.conversation != before.conversation {
            let log = self.command(&format!("log {}", before.conversation));
            return format!(
                "{head}; the conversation is over, and a new one has begun; {log} prints the old one\n"
            );
        }
        let mut text = match (is_detached, now.is_running) {
            (true, true) => format!("{head}, which goes on; {again} comes back to it\n"),
            (false, true) => format!("{head}, but {lead} runs again; {again} goes to it\n"),
            (_, false) if now.still_runs.is_some() => format!("{head}\n"),
            (_, false) => {
                format!("{head}; the program of {lead} has ended, and {again} starts it again\n")
            }
        };
        text += &self.still_runs(&now);
        let news = now.said.into_iter().filter(|it| !before.said.contains(it));
        text += &sentences(&news.collect::<Vec<_>>());
        let last = before.changes.last().map_or(0, |change| change.number);
        let new = now.changes.into_iter().filter(|it| it.number > last);
        text + &self.changes(&new.collect::<Vec<_>>())
    }

    /// Each task that the lead has `made` and that the [`opening`](Self::opening) for `before` did not
    /// have, on a line. So none is left out, also if nobody could read them then. `made` is `None` if
    /// nobody can tell now.
    fn new_tasks(&self, before: &Lead, made: Option<Vec<LeadTask>>) -> String {
        let Some(mut tasks) = made else {
            let all = host::command_for(self.daemon, "status");
            return format!(
                "Nook cannot say now which tasks the lead has made; `{all}` lists all tasks\n"
            );
        };
        tasks.retain(|task| before.tasks.iter().all(|it| it.id != task.id));
        lines(&tasks)
    }

    /// The last of the `tasks` that the lead has made, each on a line.
    fn tasks(&self, tasks: &[LeadTask]) -> String {
        let earlier = tasks.len().saturating_sub(TASKS);
        let mut text = String::new();
        if earlier > 0 {
            let all = self.command("status --json");
            let _ = writeln!(
                text,
                "tasks that it made before these: {earlier}; {all} has them"
            );
        }
        text + &lines(&tasks[earlier..])
    }

    /// That something of a program of `lead` may still run, if that is so, on a line.
    fn still_runs(&self, lead: &Lead) -> String {
        lead.still_runs.as_ref().map_or_else(String::new, |what| {
            let what = one_line(what);
            format!(
                "Nook could not stop the program of the lead, and {what}; {} tries that again, and \
                 starts the lead only once it is over\n",
                self.command("")
            )
        })
    }

    fn cleared(&self, cleared: &ClearedLead) -> String {
        let number = cleared.conversation;
        format!(
            "cleared the conversation {number} with {}; {} prints it, and {} begins a new one\n{}{}{}",
            self.lead(),
            self.command(&format!("log {number}")),
            self.command(""),
            sentences(&cleared.said),
            self.changes(&cleared.changes),
            // All of them, because no other command names them together from now on.
            lines(&cleared.tasks)
        )
    }

    /// The last of the `changes`, each on a line, with a line for each of its problems.
    fn changes(&self, changes: &[LeadChange]) -> String {
        let earlier = changes.len().saturating_sub(CHANGES);
        let mut text = String::new();
        if earlier > 0 {
            let all = self.command("status --json");
            let _ = writeln!(
                text,
                "{earlier} earlier changes were taken away too; {all} has them"
            );
        }
        for change in &changes[earlier..] {
            text += &self.change(change);
        }
        text
    }

    fn change(&self, change: &LeadChange) -> String {
        let mut paths = change.paths.clone();
        if change.more_paths > 0 {
            paths.push(format!("{} more", change.more_paths));
        }
        let what = match &change.not_compared {
            None => format!("Nook took away what the lead changed: {}", paths.join(", ")),
            Some(why) => format!(
                "Nook took away all that was in the copy, because nobody can tell what the lead \
                 changed: {why}"
            ),
        };
        let machine = match self.daemon {
            Address::Local(_) => String::new(),
            Address::Ssh(host) => format!(" on {host}"),
        };
        let kept = change.files.display();
        let hidden = if change.repositories.is_empty() {
            String::new()
        } else {
            let repositories = change.repositories.join(", ");
            format!(", and Git does not see {repositories} there")
        };
        let mut text = one_line(&format!("{what}; it is kept in {kept}{machine}{hidden}")) + "\n";
        if { change.paths.iter() }.any(|path| ANSWERS.contains(&path.as_str())) {
            text += "Claude Code keeps answers of yours in .claude/settings.local.json, such as one \
                     about a server of .mcp.json. So that change can be yours, and Claude Code asks \
                     again.\n";
        }
        text += &sentences(&change.problems);
        if change.more_problems > 0 {
            let more = change.more_problems;
            let _ = writeln!(text, "There are {more} more problems of this kind.");
        }
        text
    }

    /// The conversations of one lead, the last one first.
    fn conversations(&self, status: &LeadStatus) -> String {
        let earlier = status.cleared.iter().rev();
        let earlier = earlier.map(|number| [number.to_string(), "is over".to_owned()]);
        let current = status.lead.iter().map(|lead| {
            let state = status.state.map_or("", in_words);
            [lead.conversation.to_string(), state.to_owned()]
        });
        let rows: Vec<_> = current.chain(earlier).collect();
        if rows.is_empty() {
            let (lead, talk) = (self.lead(), self.command(""));
            return format!("nobody has talked with {lead} yet; {talk} does\n");
        }
        table("", &rows)
    }

    /// The leads of all projects, with what a person has to know of each.
    fn status(&self, leads: &[LeadStatus]) -> String {
        if leads.is_empty() {
            return "there is no project, so there is no lead\n".to_owned();
        }
        let rows: Vec<_> = leads
            .iter()
            .map(|status| {
                let about = match (&status.error, &status.lead) {
                    (Some(error), _) => error.clone(),
                    (None, Some(lead)) => {
                        format!("conversation {}: {}", lead.conversation, reads(lead))
                    }
                    (None, None) => "no conversation".to_owned(),
                };
                let state = status.state.map_or("unknown", in_words);
                [one_line(&status.label), state.to_owned(), one_line(&about)]
            })
            .collect();
        let rows = table("", &rows);
        let mut text = String::new();
        for (row, status) in rows.lines().zip(leads) {
            let _ = writeln!(text, "{row}");
            if let Some(lead) = &status.lead {
                let more = self.still_runs(lead)
                    + &sentences(&lead.said)
                    + &self.changes(&lead.changes)
                    + &self.tasks(&lead.tasks);
                for line in more.lines() {
                    let _ = writeln!(text, "  {line}");
                }
            }
        }
        text
    }
}

/// What `lead` is given to read.
fn reads(lead: &Lead) -> String {
    let branch = one_line(&lead.branch);
    match &lead.commit {
        Some(commit) => format!(
            "it is given a copy of {branch} at {} to read, without what is not committed and \
             without other branches",
            commit.get(..SHORT).unwrap_or(commit)
        ),
        None => format!("its copy of {branch} is not complete now, and the next talk repairs that"),
    }
}

/// Each of the `tasks` on a line of its own.
fn lines(tasks: &[LeadTask]) -> String {
    tasks.iter().map(|it| it.line() + "\n").collect()
}

/// Each of the sentences `said` on a line of its own.
fn sentences(said: &[String]) -> String {
    said.iter().map(|it| one_line(it) + "\n").collect()
}

fn in_words(state: LeadState) -> &'static str {
    match state {
        LeadState::Waiting => "waiting",
        LeadState::Answered => "answered",
        LeadState::Working => "working",
        LeadState::Asking => "needs you",
    }
}

/// What `--json` prints.
#[derive(Debug, Serialize)]
struct Output<'a> {
    version: u32,
    leads: Vec<OneLead<'a>>,
}

#[derive(Debug, Serialize)]
struct OneLead<'a> {
    lead: &'a str,
    label: &'a str,
    kind: &'static str,
    state: Option<LeadState>,
    reads: Vec<&'a str>,
    conversation: Option<u32>,
    agent: Option<&'a str>,
    branch: Option<&'a str>,
    commit: Option<&'a str>,
    is_running: bool,
    still_runs: Option<&'a str>,
    said: &'a [String],
    changes: &'a [LeadChange],
    tasks: &'a [LeadTask],
    cleared: &'a [u32],
    error: Option<&'a str>,
}

fn to_json(leads: &[LeadStatus]) -> anyhow::Result<String> {
    let leads = leads.iter().map(|status| {
        let lead = status.lead.as_ref();
        OneLead {
            lead: status.project.as_str(),
            label: &status.label,
            kind: "project",
            state: status.state,
            reads: vec![status.project.as_str()],
            conversation: lead.map(|lead| lead.conversation),
            agent: lead.map(|lead| &*lead.agent),
            branch: lead.map(|lead| &*lead.branch),
            commit: lead.and_then(|lead| lead.commit.as_deref()),
            is_running: lead.is_some_and(|lead| lead.is_running),
            still_runs: lead.and_then(|lead| lead.still_runs.as_deref()),
            said: lead.map_or(&[], |lead| &lead.said),
            changes: lead.map_or(&[], |lead| &lead.changes),
            tasks: lead.map_or(&[], |lead| &lead.tasks),
            cleared: &status.cleared,
            error: status.error.as_deref(),
        }
    });
    let output = Output {
        version: JSON_VERSION,
        leads: leads.collect(),
    };
    let json = serde_json::to_string_pretty(&output).context("could not write the JSON")?;
    Ok(json + "\n")
}

pub mod tools;

#[cfg(test)]
mod tests;
