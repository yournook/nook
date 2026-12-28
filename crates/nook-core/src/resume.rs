//! Going on in the conversation that the agent of a task had last.
//!
//! A retry starts a new conversation, and a resumed task goes on in the last one. Only the agent
//! keeps what was said, in a file that it names through its hook, or that Nook finds with the ID
//! that the agent printed ([`printed`]). That record can be gone, for
//! example because the agent deletes old ones. So Nook looks for it when the user asks, again
//! just before the agent starts, and once more if the agent ends at once. A task whose
//! conversation is gone is no Error: the user is asked whether to retry it. If a variable decides
//! about the login, the conversation can still be there. If it is, they are also told that it goes
//! on without that ([`in_the_way`]).

pub(crate) mod in_the_way;
pub(crate) mod lead;
pub(crate) mod printed;
pub(crate) mod record;
pub(crate) mod undelivered;

use std::fs;
use std::io::{self, BufReader, ErrorKind, Read as _};
use std::path::{Path, PathBuf};

use nook_agent::{Kind, Resume};
use serde::{Deserialize, Serialize};
use tokio::task::spawn_blocking;

use crate::Error;
use crate::account::{Accounts, Obstacle};
use crate::config::{self, Config};
use crate::conversation::{self, BeforeRun};
use crate::environment::Environment;
use crate::error::describe;
use crate::event::{AccountUsed, RecordedEvent, SessionReported, Verdict};
use crate::note::read_end;
use crate::prompt::parts::{GATES, Parts, REJECTED};
use crate::requests::asked_now;
use crate::resume::in_the_way::{ask_about, why_not};
use crate::resume::record::Mark;
use crate::retry_stop;
use crate::status::TaskDetails;
use crate::task::history::History;
use crate::task::{Task, TaskId, TaskState};
use crate::task_log;

/// How much of a record Nook reads until something was said in it. The first message can have
/// pictures.
const RECORD_LIMIT: u64 = 1 << 24;

/// How much of the end of what an agent printed Nook reads.
const PRINTED_LIMIT: usize = 1 << 14;

/// A conversation of an agent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Conversation {
    /// The name of the agent.
    pub(crate) agent: String,
    /// The kind that it had then.
    pub(crate) kind: Option<Kind>,
    /// The ID.
    pub(crate) session: String,
    /// The file in which the agent keeps it, if it named one.
    pub(crate) transcript: Option<PathBuf>,
    /// The account in which it began. No other one can go on in it. `None` for the one that every
    /// agent finds by itself.
    pub(crate) account: Option<AccountUsed>,
}

/// The conversations in the runs of a task, as far as one of them can go on.
#[derive(Debug, Default)]
pub(crate) struct Conversations {
    /// That of the last run whose agent started, if its ID is known.
    last: Option<Conversation>,
    /// The last one before that run.
    before: Option<Conversation>,
}

impl Conversations {
    /// An agent starts, which goes on in the last conversation if it `resumes`.
    pub(crate) fn begin(&mut self, resumes: bool) {
        self.before.clone_from(&self.last);
        if !resumes {
            self.last = None;
        }
    }

    /// The `agent` said which conversation it has.
    pub(crate) fn report(
        &mut self,
        agent: String,
        kind: Option<Kind>,
        account: Option<AccountUsed>,
        reported: SessionReported,
    ) {
        self.last = Some(Conversation {
            agent,
            kind,
            session: reported.session,
            transcript: reported.transcript,
            account,
        });
    }

    /// Nothing happened in the last one, so the one before it counts again.
    pub(crate) fn go_back(&mut self) {
        self.last = self.before.take();
    }

    pub(crate) fn last(&self) -> Option<&Conversation> {
        self.last.as_ref()
    }
}

/// Fails, with the reason, unless a task in this state can be resumed.
pub(crate) fn check_state(state: TaskState) -> Result<(), String> {
    let why = match state {
        TaskState::NeedsReview
        | TaskState::Passed
        | TaskState::Failed
        | TaskState::Error
        | TaskState::Dropped => return Ok(()),
        TaskState::Waiting | TaskState::Queued => "its agent has not started yet",
        TaskState::Preparing | TaskState::Running | TaskState::Verifying => "it has not stopped",
        TaskState::Cleaned | TaskState::Merged => "it is closed",
    };
    Err(why.to_owned())
}

/// Fails, with the reason, unless `agent` can go on in `conversation` now. `talks` says whether
/// the user talks to it on a terminal. This reads the record.
pub(crate) fn check(
    conversation: Option<&Conversation>,
    agent: &config::Agent,
    talks: bool,
) -> Result<(), String> {
    match look_for(conversation, agent, talks) {
        Ok(Ok(())) => Ok(()),
        Ok(Err(error)) => Err(format!(
            "the record of its last conversation cannot be read: {error}"
        )),
        Err(why) => Err(why),
    }
}

/// Whether the agent of the task with `history` can neither go on in its last conversation now nor
/// later, because of its account, its agent, or its record, unless a person changes the settings.
/// An error that says nothing about them can be over in a moment. `talks` says whether the user
/// talks to the agent.
pub(crate) fn can_never_go_on(
    history: &History,
    accounts: &Accounts,
    config: &Config,
    talks: bool,
) -> bool {
    why_never(history, accounts, config, talks).is_some()
}

/// Like [`can_never_go_on`], but why that is so, or `None` if it is not.
pub(crate) fn why_never(
    history: &History,
    accounts: &Accounts,
    config: &Config,
    talks: bool,
) -> Option<String> {
    let conversation = history.conversation();
    // First, because the record is in the home of the account.
    let obstacle = accounts.check(conversation, &config.env).err();
    if let Some(Obstacle::Now(_)) = obstacle {
        return None;
    }
    let agent = match agent_of(history, config) {
        Ok(agent) => agent,
        Err(error) => return Some(describe(&error)),
    };
    match obstacle {
        Some(obstacle) => Some(why_not(obstacle, conversation, agent, talks)),
        None => look_for(conversation, agent, talks).err(),
    }
}

/// Like [`check`], but an error that says nothing about the record itself, such as too many open
/// files, is the inner one.
fn look_for(
    conversation: Option<&Conversation>,
    agent: &config::Agent,
    talks: bool,
) -> Result<io::Result<()>, String> {
    let name = &agent.name;
    let Some(kind) = agent.kind else {
        return Err(format!(
            "the agent {name} has no `kind`, so Nook does not know how to resume it"
        ));
    };
    let Some(resume) = kind.resume() else {
        let title = kind.title();
        return Err(format!("Nook cannot resume a conversation of {title} yet"));
    };
    let Some(conversation) = conversation else {
        return Err("the ID of its last conversation is not known".to_owned());
    };
    if conversation.kind != agent.kind {
        return Err(format!(
            "the agent {name} has another `kind` than in its last conversation"
        ));
    }
    let args = if talks {
        agent.interactive_args().map_err(|error| describe(&error))?
    } else {
        &agent.args
    };
    (resume.check)(args, agent.sandbox.as_ref(), &conversation.session)?;
    let Some(record) = &conversation.transcript else {
        return Err("its agent never said where it keeps its last conversation".to_owned());
    };
    let gone = format!(
        "the record of its last conversation is gone: {}",
        record.display()
    );
    match is_remembered(record, &conversation.session, resume) {
        Ok(true) => Ok(Ok(())),
        Ok(false) => Err(gone),
        Err(error) => match error.kind() {
            ErrorKind::NotFound | ErrorKind::NotADirectory => Err(format!("{gone}: {error}")),
            _ => Ok(Err(error)),
        },
    }
}

/// Whether the agent that `resume` is about can go on with the record of `session` at `path`.
fn is_remembered(path: &Path, session: &str, resume: Resume) -> io::Result<bool> {
    let Some(file) = record::open(path)? else {
        return Ok(false);
    };
    (resume.remembers)(session, &mut BufReader::new(file.take(RECORD_LIMIT)))
}

/// Why `agent`, which is about to start in `environment`, cannot go on in `conversation` anymore,
/// or `None` if it can or if the record cannot be read now: the agent then finds out itself. It is
/// the reason for the state of the task then.
pub(crate) async fn is_gone(
    conversation: &Conversation,
    agent: &config::Agent,
    accounts: &Accounts,
    environment: &Environment,
    talks: bool,
) -> Option<String> {
    let (conversation, agent) = (conversation.clone(), agent.clone());
    let (accounts, environment) = (accounts.clone(), environment.clone());
    let looked = spawn_blocking(move || {
        // First, because the record is in the home of the account.
        let obstacle = accounts.lasting(&conversation, &environment);
        if let Some(asks) = obstacle.and_then(|it| ask_about(it, &conversation, &agent, talks)) {
            return Err(asks);
        }
        look_for(Some(&conversation), &agent, talks).map_err(ask)
    });
    let looked = looked.await;
    let looked = looked.expect("reading a record does not panic");
    if let Ok(Err(error)) = &looked {
        tracing::warn!(%error, "could not look for the record of a conversation");
    }
    looked.err()
}

/// Like [`is_gone`] for an agent that has failed without a word to Nook, and whose log is in
/// `logs`, the directory of the run. It can also have printed that it does not know the
/// conversation, after the first `earlier` bytes there, which are not from this agent.
pub(crate) async fn was_lost(
    conversation: &Conversation,
    agent: &config::Agent,
    accounts: &Accounts,
    environment: &Environment,
    talks: bool,
    logs: &Path,
    earlier: u64,
) -> Option<String> {
    let is_gone = is_gone(conversation, agent, accounts, environment, talks);
    if let Some(reason) = is_gone.await {
        return Some(reason);
    }
    let kind = conversation.kind?;
    let (session, is_lost) = (conversation.session.clone(), kind.resume()?.is_lost);
    // On a terminal, all of it is in the first.
    let logs = [task_log::agent_stdout(logs), task_log::agent_stderr(logs)];
    let says_so = spawn_blocking(move || {
        logs.iter().any(|log| {
            let length = fs::metadata(log).map_or(0, |log| log.len());
            let printed = usize::try_from(length.saturating_sub(earlier)).unwrap_or(usize::MAX);
            let printed = read_end(log, printed.min(PRINTED_LIMIT));
            printed.is_ok_and(|(printed, _)| is_lost(&session, &printed))
        })
    });
    let says_so = says_so.await.expect("reading a log does not panic");
    let title = kind.title();
    says_so.then(|| {
        ask(format!(
            "{title} does not know its last conversation anymore"
        ))
    })
}

/// Where the record of `conversation` ends, just before an agent goes on in it. `None` if it
/// cannot be read, so that nobody can tell later what the agent added.
pub(crate) async fn mark(conversation: &Conversation) -> Option<Mark> {
    let path = conversation.transcript.clone()?;
    let marked = spawn_blocking(move || Mark::at_end_of(&path).map_err(|error| (path, error)));
    let marked = marked.await.expect("reading a record does not panic");
    marked
        .inspect_err(|(path, error)| {
            tracing::warn!(path = %path.display(), %error, "could not look where a record ends");
        })
        .ok()
}

/// What the user is asked about a task whose conversation is gone.
const ANEW: &str = "; retry the task in a new conversation?";

/// Asks the user what to do about a task whose conversation is gone, and says `why` it is.
pub(crate) fn ask(why: String) -> String {
    why + ANEW
}

/// The reason in what [`is_gone`] says, without what the user is asked. For a new conversation that
/// began without that question.
pub(crate) fn without_question(asks: &str) -> &str {
    let why = asks.strip_suffix(ANEW).unwrap_or(asks);
    in_the_way::without_advice(why)
}

/// The error for a user who wanted to resume `task`, with `why` that is not possible and what
/// they can do instead.
pub(crate) fn refuse(task: &Task, why: &str) -> Error {
    Error::other(refusal(task.id, task.state, why))
}

/// What the user is told who wanted to resume the task `id` in `state`, see [`refuse`].
fn refusal(id: TaskId, state: TaskState, why: &str) -> String {
    let retry = "in a new conversation";
    let instead = match state {
        TaskState::Failed | TaskState::Error | TaskState::Dropped => {
            format!("; `nook task retry {id}` runs its agent {retry}")
        }
        TaskState::NeedsReview => {
            format!("; to run its agent {retry}, reject it and then use `nook task retry {id}`")
        }
        TaskState::Passed => {
            format!("; talk about it in the terminal UI to start an agent {retry}")
        }
        _ => String::new(),
    };
    format!("task {id} cannot be resumed: {why}{instead}")
}

/// What a resume of a task does if the user writes nothing for it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct IfResumed {
    /// The name of the agent that has the conversation, which is not always that of the last run.
    pub agent: String,
    /// Whether the user talks to it on a terminal.
    pub talks: bool,
    /// What the user wrote last, if no agent got it yet. The agent gets it then.
    pub prompt: Option<String>,
}

impl IfResumed {
    /// What it does for the task with `history`, if `agent` goes on. `talks` says whether the user
    /// talks to it.
    pub(crate) fn of(history: &History, agent: &config::Agent, talks: bool) -> Self {
        let left = { history.undelivered.last() }.filter(|_| agent.takes_prompt(talks));
        Self {
            agent: agent.name.clone(),
            talks,
            prompt: left.map(str::to_owned),
        }
    }
}

/// The agent in `config` that goes on in the last conversation of the task with `history`, or that
/// of its last run if it had none.
pub(crate) fn agent_of<'a>(
    history: &History,
    config: &'a Config,
) -> Result<&'a config::Agent, Error> {
    let name = history.conversation().map(|it| it.agent.as_str());
    config.agent(name.or(history.agent()))
}

/// What a resume of `task` does now. `config` reads the present settings, which a resume uses too,
/// so that a user who corrected them can go on. It is called only if the state of the task allows a
/// resume.
///
/// # Errors
///
/// Fails, with the reason, if it cannot be resumed.
pub(crate) fn if_resumed(
    task: &Task,
    history: &History,
    accounts: &Accounts,
    config: impl FnOnce() -> Result<Config, Error>,
) -> Result<IfResumed, String> {
    check_state(task.state)?;
    let config = config().map_err(|error| describe(&error))?;
    if_it_goes_on(history, accounts, &config, history.was_created_to_talk())
}

/// What a run does now in which the agent of the task with `history` goes on in its last
/// conversation. `talks` says whether the user talks to it.
///
/// # Errors
///
/// Fails, with the reason, if it cannot go on.
pub(crate) fn if_it_goes_on(
    history: &History,
    accounts: &Accounts,
    config: &Config,
    talks: bool,
) -> Result<IfResumed, String> {
    let agent = agent_of(history, config).map_err(|error| describe(&error))?;
    // First, because the record is in the home of the account.
    let checked = accounts.check(history.conversation(), &config.env);
    checked.map_err(|obstacle| why_not(obstacle, history.conversation(), agent, talks))?;
    check(history.conversation(), agent, talks)?;
    Ok(IfResumed::of(history, agent, talks))
}

impl TaskDetails {
    /// Whether the task can be resumed now, and why if it cannot, for people. `None` if tasks in
    /// its state never can.
    #[must_use]
    pub fn about_resume(&self) -> Option<String> {
        if !self.has_held_retry() {
            check_state(self.task.state).ok()?;
        }
        let why_not = self.cannot_resume.as_ref();
        Some(why_not.map_or_else(|| "yes".to_owned(), |why| format!("no, {why}")))
    }

    /// Why the task cannot be resumed now, and what the user can do instead, in the words with
    /// which the daemon refuses it. `None` if it can. The commands in it that are not from
    /// `cannot_resume` are for the machine of the daemon.
    #[must_use]
    pub fn refusal_to_resume(&self) -> Option<String> {
        let why = self.cannot_resume.as_ref()?;
        Some(if self.has_held_retry() {
            retry_stop::resume::refusal(self.task.id, why)
        } else {
            refusal(self.task.id, self.task.state, why)
        })
    }
}

/// What the agent is told that goes on in the run that `events` end in, or `None` if that run is
/// another one, or if the user says it on the terminal. `task` is the task that they belong to,
/// and `logs` its log directory.
///
/// The agent remembers what it was asked before. What happened after its last words is new to it.
pub(crate) fn opening(task: &Task, logs: &Path, events: &[RecordedEvent]) -> Option<String> {
    let BeforeRun {
        start,
        stands,
        details,
        mut undelivered,
        ..
    } = conversation::at_start(task, logs, events, |start| start.resumes)?;
    let retry = start.retry.as_ref()?;
    if retry.interactive && retry.prompt.is_none() {
        return None;
    }
    let beginning = format!(
        "You go on with task {}, which had stopped. What you changed is still here, in this \
         worktree and on the branch {}.\n",
        task.id, task.branch
    );
    let mut parts = Parts::default();
    parts.tell("Where the task stands", stands);
    if let Some(failed) = conversation::failed_gates(&details) {
        parts.tell(GATES, failed);
    }
    if let Some(Verdict::Rejected { reason }) = { details.decision }.map(|it| it.verdict) {
        parts.tell(REJECTED, reason);
    }
    // It is what they ask for now.
    undelivered.pop_if(|last| retry.prompt.as_ref() == Some(last));
    for asked in undelivered {
        parts.ask("What the user asked for since you stopped", asked);
    }
    let now = retry.prompt.as_deref();
    let now = asked_now(now.unwrap_or("Go on from where you stopped."));
    Some(parts.between(&beginning, &now))
}

#[cfg(test)]
mod tests;
