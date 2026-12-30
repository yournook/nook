//! `nook lead`: talk with the lead of the current project or of a group, and look after the
//! conversations.

use std::fmt::Write as _;
use std::time::SystemTime;

use anyhow::{Context, bail};
use clap::{Args, Subcommand};
use nook_client::clock::{Now, TimeZone};
use nook_client::text::{everything, one_line};
use nook_client::{self as client, Address, Attempt, Connection, unexpected};
use nook_core::project::group::ProjectGroup;
use nook_core::protocol::{
    ClearedLead, Lead, LeadChange, LeadCopy, LeadDid, LeadKey, LeadState, LeadStatus, LeadTask,
    Request, Response,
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

/// How many digits of a commit are shown.
const SHORT: usize = 12;

/// Talk with the lead of the current project or of a group, outside of any task.
///
/// The lead is an agent that answers questions about the project. It is given a copy of the
/// default branch to read, without what you have not committed and without other branches.
/// It changes nothing: what it writes there is taken away, kept, and shown to you.
/// With `--group`, it is the lead of that group and is given a copy of each of its projects.
///
/// Ask it for a task, and it adds one to the queue of the project without another question.
/// `nook lead status` names the tasks that it has made, and `nook task drop` cancels one.
/// Ask it for something that needs several tasks, and it drafts a plan of them. None is created
/// before you agree with `nook lead plan`.
///
/// You can leave it with ctrl+g q and come back. If nobody is there for 10 minutes and it
/// is not in the middle of an answer, its program ends, and the next talk goes on in the
/// same conversation.
#[derive(Debug, Args)]
pub struct LeadArgs {
    /// Go to the lead of this group, and not to that of the current project.
    #[arg(long, global = true, value_name = "GROUP")]
    group: Option<String>,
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
    /// List the conversations with the lead.
    List,
    May(may::MayArgs),
    /// Show a plan of several tasks that the lead has drafted, and create them if you agree.
    ///
    /// All of them are created, or none. If you say no, tell the lead what to change, and it drafts
    /// another plan.
    ///
    /// If the output is no terminal, only the file of tasks is printed, and nobody is asked:
    /// `nook lead plan > plan.toml` lets you change it yourself for `nook run --file`.
    Plan {
        /// The number of the plan [default: the first one that waits for you, or else the last one].
        number: Option<u32>,
        /// The number of the conversation in which it was drafted [default: the one that goes on, or
        /// else the last one that has plans].
        #[arg(long)]
        conversation: Option<u32>,
    },
    /// Show the tasks that the lead suggests from issues, with the whole text of each issue and prompt.
    ///
    /// These are the ones that you can choose now, by typing their numbers to the lead.
    Suggestions,
    /// Show how the leads of all projects and groups stand, or only that of `--group`.
    Status {
        /// Print one JSON object.
        #[arg(long)]
        json: bool,
    },
    /// Whatever else stands there, such as the name of a project.
    #[command(external_subcommand)]
    Unknown(Vec<String>),
}

pub fn run(daemon: &Address, args: &LeadArgs) -> anyhow::Result<()> {
    let group = args.group.as_deref();
    let open = || Whose::open(daemon, group);
    match &args.action {
        None => {
            session::ensure_terminal()?;
            talk(open()?)
        }
        Some(LeadCommand::Clear) => clear(open()?),
        Some(LeadCommand::Log { conversation }) => log(open()?, *conversation),
        Some(LeadCommand::List) => list(open()?),
        Some(LeadCommand::May(args)) => may::run(open()?, args),
        Some(LeadCommand::Plan {
            number,
            conversation,
        }) => plan::run(open()?, *conversation, *number),
        Some(LeadCommand::Suggestions) => suggestions(open()?),
        Some(LeadCommand::Status { json }) => {
            let leads = match group {
                Some(_) => vec![open()?.status()?],
                None => leads(&mut host::connect(daemon)?)?,
            };
            let text = if *json {
                to_json(&leads)?
            } else {
                status(daemon, &leads, here(&TimeZone::system()))
            };
            terminal::print(&text)
        }
        Some(LeadCommand::Unknown(words)) => bail!("{}", refusal(group, words)),
    }
}

/// Why `nook lead` does nothing with these `words`, which are no command of it.
fn refusal(group: Option<&str>, words: &[String]) -> String {
    let word = words.first().map_or("", String::as_str);
    let is_group = |it: &String| it == "--group" || it.starts_with("--group=");
    // What follows such a word is not taken for an option.
    if group.is_some() || words.iter().any(is_group) {
        return format!(
            "a lead is that of a project or of a group, not of both; leave out either {word:?} or \
             `--group`"
        );
    }
    format!(
        "`nook lead` has no command {word:?}; for the lead of a project, run it in the directory of \
         the project, and for that of a group, name the group with `--group`"
    )
}

/// The lead that a command is about.
struct Whose {
    daemon: Address,
    lead: LeadKey,
    /// What a person reads for the project or the group.
    label: String,
    zone: TimeZone,
    connection: Connection,
}

impl Whose {
    /// Connects to `daemon`, which is started if none runs, and finds the `group` there, or else the
    /// project of the current directory.
    fn open(daemon: &Address, group: Option<&str>) -> anyhow::Result<Self> {
        let Some(name) = group else {
            let here = Here::open(daemon)?;
            return Ok(Self {
                lead: LeadKey::Project(here.name()),
                daemon: here.daemon,
                label: here.label,
                zone: TimeZone::system(),
                connection: here.connection,
            });
        };
        let mut connection = host::connect(daemon)?;
        let group = ProjectGroup::find(connection.projects(None)?.groups, name)?;
        Ok(Self {
            daemon: daemon.clone(),
            lead: LeadKey::Group(group.id),
            label: group.name.to_string(),
            zone: TimeZone::system(),
            connection,
        })
    }

    fn shown(&self) -> Shown<'_> {
        Shown::new(&self.daemon, &self.lead, &self.label, here(&self.zone))
    }

    fn status(&mut self) -> anyhow::Result<LeadStatus> {
        let mut leads = leads(&mut self.connection)?.into_iter();
        let status = leads.find(|it| it.of == self.lead);
        status.with_context(|| format!("the {} was removed just now", self.lead.kind()))
    }
}

/// When it is now, where the person is.
fn here(zone: &TimeZone) -> Now<'_> {
    Now {
        at: SystemTime::now(),
        zone,
    }
}

/// Starts the lead unless it runs, and shows its terminal until it ends or the user leaves.
fn talk(mut whose: Whose) -> anyhow::Result<()> {
    let (daemon, key) = (whose.daemon.clone(), whose.lead.clone());
    let zone = whose.zone.clone();
    let mut shown = Shown::new(&daemon, &key, &whose.label, here(&zone));
    // The first talk makes the copies, which can take a while with a large repository.
    terminal::print(&format!("going to {}\n", shown.lead()))?;
    let start = Request::StartLead { lead: key.clone() };
    let lead = lead_of(&mut whose.connection, &start)?;
    terminal::print(&shown.opening(&lead))?;
    let attached = { whose.connection }.attach_lead(key.clone(), session::window_size());
    let left = attached.and_then(session::show);
    // Also after a failure, because the program can have ended before anybody was attached.
    let is_detached = matches!(left, Ok(Left::Detached));
    let now = now(&daemon, key.clone());
    let made = tasks_of(&daemon, key.clone(), lead.conversation);
    // They can have been there for days.
    shown.now = here(&zone);
    let text = shown.parting(&lead, is_detached, now) + &shown.new_tasks(&lead, made);
    terminal::print(&text)?;
    left.map(drop)
}

/// The tasks that a lead has made, as far as somebody can tell.
struct Made {
    tasks: Vec<LeadTask>,
    /// The projects whose tasks nobody can read now, each with why.
    unread: Vec<String>,
}

/// The tasks that the lead has made in this `conversation`, also if that is over by now. `None` if
/// nobody can tell.
fn tasks_of(daemon: &Address, lead: LeadKey, conversation: u32) -> Option<Made> {
    let request = Request::ListLeadTasks { lead, conversation };
    let Ok(Attempt::Ready(mut connection)) = client::attempt(daemon) else {
        return None;
    };
    match connection.request(&request) {
        Ok(Response::LeadTasks { tasks, unread }) => Some(Made { tasks, unread }),
        _ => None,
    }
}

/// The lead as it is now, or `None` if the daemon does not run anymore.
fn now(daemon: &Address, lead: LeadKey) -> anyhow::Result<Option<Lead>> {
    // Not `connect`, which would start a daemon if this one has stopped.
    match client::attempt(daemon)? {
        Attempt::Ready(mut connection) => {
            lead_of(&mut connection, &Request::ShowLead { lead }).map(Some)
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

fn clear(mut whose: Whose) -> anyhow::Result<()> {
    let lead = whose.lead.clone();
    match whose.connection.request(&Request::ClearLead { lead })? {
        Response::LeadCleared(cleared) => terminal::print(&whose.shown().cleared(&cleared)),
        other => Err(unexpected(other)),
    }
}

fn log(mut whose: Whose, conversation: Option<u32>) -> anyhow::Result<()> {
    let mut copier = Copier::new();
    let text = whose.connection.read_lead_log(whose.lead, conversation)?;
    if copier.copy(text)?.is_break() {
        return Ok(());
    }
    copier.finish()
}

fn list(mut whose: Whose) -> anyhow::Result<()> {
    let status = whose.status()?;
    if let Some(error) = status.error {
        bail!("{error}");
    }
    terminal::print(&whose.shown().conversations(&status))
}

fn suggestions(mut whose: Whose) -> anyhow::Result<()> {
    let lead = whose.lead.clone();
    match whose
        .connection
        .request(&Request::ShowLeadSuggestions { lead })?
    {
        // Nook wrote only a part of it.
        Response::LeadAnswered { text } => terminal::print(&(everything(&text) + "\n")),
        other => Err(unexpected(other)),
    }
}

/// What a person reads about a lead.
struct Shown<'a> {
    daemon: &'a Address,
    key: &'a LeadKey,
    /// What people call the project or the group.
    label: String,
    now: Now<'a>,
}

impl<'a> Shown<'a> {
    fn new(daemon: &'a Address, key: &'a LeadKey, label: &str, now: Now<'a>) -> Self {
        Self {
            daemon,
            key,
            label: one_line(label),
            now,
        }
    }

    fn lead(&self) -> String {
        format!("the lead of {}", self.label)
    }

    /// How the user calls `nook lead` with `arguments`, in backticks.
    fn command(&self, arguments: &str) -> String {
        let group = match self.key {
            LeadKey::Project(_) => String::new(),
            // The ID needs no quotes in any shell.
            LeadKey::Group(id) if !is_plain(&self.label) => format!("--group {id} "),
            LeadKey::Group(_) => format!("--group {} ", self.label),
        };
        let command = host::command_for(self.daemon, &format!("lead {group}{arguments}"));
        format!("`{}`", command.trim_end())
    }

    /// What is said before the session of `lead` is shown.
    fn opening(&self, lead: &Lead) -> String {
        let mut text = format!(
            "{} is the agent {:?}, and changes nothing: what it writes is taken away and kept\n{}\n",
            self.lead(),
            lead.agent,
            reads(self.key, lead)
        );
        text += &copies(self.key, lead);
        if lead.can_make_tasks {
            text += "ask it for a task, and it adds one to the queue; it drafts several for you to \
                     agree to\n";
        }
        let does = lead.may.does().join(" and ");
        if !does.is_empty() {
            let may = self.command("may");
            let _ = writeln!(
                text,
                "without being asked, it {does}; {may} shows and changes that"
            );
        }
        text += &sentences(&lead.said);
        text += &sentences(&lead.plans);
        let new: Vec<_> = { lead.did.iter() }.filter(|did| did.is_new).collect();
        if !new.is_empty() {
            text += "it did this by itself since somebody looked last:\n";
        }
        text += &self.by_itself(&new);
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
        let said = { now.said.iter() }.filter(|it| !before.said.contains(it));
        let plans = { now.plans.iter() }.filter(|it| !before.plans.contains(it));
        let mut news = sentences(&said.chain(plans).cloned().collect::<Vec<_>>());
        let was_there = |did: &LeadDid| {
            { before.did.iter() }.any(|it| (it.at, &it.text) == (did.at, &did.text))
        };
        let did: Vec<_> = { now.did.iter() }.filter(|did| !was_there(did)).collect();
        news += &self.by_itself(&did);
        if now.conversation != before.conversation {
            let log = self.command(&format!("log {}", before.conversation));
            return format!(
                "{head}; the conversation is over, and a new one has begun; {log} prints the old \
                 one\n{news}"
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
        text += &news;
        let last = before.changes.last().map_or(0, |change| change.number);
        let new = now.changes.into_iter().filter(|it| it.number > last);
        text + &self.changes(&new.collect::<Vec<_>>())
    }

    /// Each task that the lead has `made` and that the [`opening`](Self::opening) for `before` did not
    /// have, on a line. So none is left out, also if nobody could read them then. `made` is `None` if
    /// nobody can tell now.
    fn new_tasks(&self, before: &Lead, made: Option<Made>) -> String {
        let Some(Made { mut tasks, unread }) = made else {
            let all = host::command_for(self.daemon, "status");
            return format!(
                "Nook cannot say now which tasks the lead has made; `{all}` lists all tasks\n"
            );
        };
        // Each project of a group has a task 1.
        let which = |task: &LeadTask| (task.project.clone(), task.id);
        tasks.retain(|task| before.tasks.iter().all(|it| which(it) != which(task)));
        let mut text = lines(&tasks);
        for why in unread {
            let why = one_line(&why);
            let _ = writeln!(
                text,
                "Nook cannot say now which tasks the lead has made for {why}"
            );
        }
        text
    }

    /// Each thing that the lead `did` without being asked, with its time, on a line.
    fn by_itself(&self, did: &[&LeadDid]) -> String {
        let lines = did.iter().map(|it| client::lead::did(it, self.now) + "\n");
        lines.collect()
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
            "cleared the conversation {number} with {}; {} prints it, and {} begins a new one\n{}{}{}{}",
            self.lead(),
            self.command(&format!("log {number}")),
            self.command(""),
            sentences(&cleared.said),
            self.by_itself(&cleared.did.iter().collect::<Vec<_>>()),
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
        let machine = match self.daemon {
            Address::Local(_) => None,
            Address::Ssh(host) => Some(host.to_string()),
        };
        sentences(&client::lead::change(self.key, change, machine.as_deref()))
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
}

/// These `leads`, with what a person has to know of each.
fn status(daemon: &Address, leads: &[LeadStatus], now: Now<'_>) -> String {
    if leads.is_empty() {
        return "there is no project, so there is no lead\n".to_owned();
    }
    let rows: Vec<_> = leads
        .iter()
        .map(|status| {
            let about = match (&status.error, &status.lead) {
                (Some(error), _) => error.clone(),
                (None, Some(lead)) => {
                    let reads = reads(&status.of, lead);
                    format!("conversation {}: {reads}", lead.conversation)
                }
                (None, None) => "no conversation".to_owned(),
            };
            let label = one_line(&status.label);
            // A project can have the same name.
            let label = match status.of {
                LeadKey::Project(_) => label,
                LeadKey::Group(_) => format!("{label} (group)"),
            };
            let state = status.state.map_or("unknown", in_words);
            [label, state.to_owned(), one_line(&about)]
        })
        .collect();
    let rows = table("", &rows);
    let mut text = String::new();
    for (row, status) in rows.lines().zip(leads) {
        let _ = writeln!(text, "{row}");
        let mut more = sentences(&status.plans);
        if let Some(lead) = &status.lead {
            let shown = Shown::new(daemon, &status.of, &status.label, now);
            more += &copies(&status.of, lead);
            more += &shown.still_runs(lead);
            more += &sentences(&lead.said);
            more += &sentences(&lead.plans);
            let last = &lead.did[lead.did.len().saturating_sub(TASKS)..];
            more += &shown.by_itself(&last.iter().collect::<Vec<_>>());
            more += &shown.changes(&lead.changes);
            more += &shown.tasks(&lead.tasks);
        }
        for line in more.lines() {
            let _ = writeln!(text, "  {line}");
        }
    }
    text
}

/// Whether every shell takes `name` as it is.
fn is_plain(name: &str) -> bool {
    let is_plain = |it: char| it.is_ascii_alphanumeric() || matches!(it, '-' | '_' | '.');
    name.starts_with(|it: char| it.is_ascii_alphanumeric()) && name.chars().all(is_plain)
}

/// What `lead` is given to read, that of `key`.
fn reads(key: &LeadKey, lead: &Lead) -> String {
    let limits = "to read, without what is not committed and without other branches";
    match (key, &lead.copies[..]) {
        (LeadKey::Project(_), [copy]) => {
            let branch = one_line(&copy.branch);
            match short(copy) {
                Some(commit) => format!("it is given a copy of {branch} at {commit} {limits}"),
                None => format!(
                    "its copy of {branch} is not complete now, and the next talk repairs that"
                ),
            }
        }
        _ => format!("it is given a copy of each project {limits}"),
    }
}

/// A line for each project of a group with what `lead`, that of `key`, is given of it. That of a
/// project has only one, which [`reads`] names.
fn copies(key: &LeadKey, lead: &Lead) -> String {
    let LeadKey::Group(_) = key else {
        return String::new();
    };
    let line = |copy: &LeadCopy| {
        let label = one_line(&copy.label);
        match short(copy) {
            Some(commit) => format!("{label}: {} at {commit}\n", one_line(&copy.branch)),
            None => format!("{label}: cannot be read now\n"),
        }
    };
    lead.copies.iter().map(line).collect()
}

/// The first digits of the commit that is in `copy`.
fn short(copy: &LeadCopy) -> Option<&str> {
    let commit = copy.commit.as_deref()?;
    Some(commit.get(..SHORT).unwrap_or(commit))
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
    copies: &'a [LeadCopy],
    is_running: bool,
    still_runs: Option<&'a str>,
    said: Vec<&'a str>,
    changes: &'a [LeadChange],
    tasks: &'a [LeadTask],
    did: &'a [LeadDid],
    cleared: &'a [u32],
    error: Option<&'a str>,
}

fn to_json(leads: &[LeadStatus]) -> anyhow::Result<String> {
    let leads = leads.iter().map(|status| {
        let lead = status.lead.as_ref();
        // Those of the plans that wait are sentences like the others there.
        let said = lead.map_or(&[][..], |lead| &lead.said).iter();
        let plans = lead.map_or(&status.plans, |lead| &lead.plans);
        let copies: &[LeadCopy] = lead.map_or(&[], |lead| &lead.copies);
        // A group has one of each for each project, which are in `copies`.
        let copy = match status.of {
            LeadKey::Project(_) => copies.first(),
            LeadKey::Group(_) => None,
        };
        OneLead {
            lead: status.of.name().as_str(),
            label: &status.label,
            kind: status.of.kind(),
            state: status.state,
            reads: status.reads.iter().map(|it| it.name.as_str()).collect(),
            conversation: lead.map(|lead| lead.conversation),
            agent: lead.map(|lead| &*lead.agent),
            branch: copy.map(|copy| &*copy.branch),
            commit: copy.and_then(|copy| copy.commit.as_deref()),
            copies,
            is_running: lead.is_some_and(|lead| lead.is_running),
            still_runs: lead.and_then(|lead| lead.still_runs.as_deref()),
            said: said.chain(plans).map(String::as_str).collect(),
            changes: lead.map_or(&[], |lead| &lead.changes),
            tasks: lead.map_or(&[], |lead| &lead.tasks),
            did: lead.map_or(&[], |lead| &lead.did),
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

mod may;
mod plan;
pub mod tools;

#[cfg(test)]
mod tests;
