//! Only the agent keeps what was said, in a file that it names through its hook, or that nook finds
//! with the ID that the agent printed ([`printed`]). That record can be gone, for example because
//! the agent deletes old ones. So nook looks for it when the user asks, again just before the agent
//! starts, and once more if the agent ends at once. A task whose conversation is gone is no Error:
//! the user is asked whether to retry it.

use std::fs;
use std::io::{self, BufReader, ErrorKind, Read as _};
use std::path::Path;

use nook_agent::Resume;
use nook_protocol::event::{RecordedEvent, Verdict};
use nook_protocol::requests::asked_now;
use tokio::task::spawn_blocking;

use crate::Error;
use crate::records::config::{self, Config};
use crate::records::conversation::{self, BeforeRun};
use crate::records::note::read_end;
use crate::records::prompt::parts::{GATES, Parts, REJECTED};
use crate::records::task::Task;
use crate::records::task::conversations::{ANEW, Conversation};
use crate::records::task::history::History;
use crate::records::task_log;
use crate::run::account::{Accounts, Obstacle};
use crate::run::resume::in_the_way::{ask_about, why_not};
use crate::run::resume::record::Mark;
use crate::system::environment::Environment;
use crate::system::error::describe;

pub use nook_protocol::resume::*;

pub(crate) mod in_the_way;
pub(crate) mod printed;
pub(crate) mod record;

/// How much is read of a record until something was said in it. The first message can have
/// pictures.
const RECORD_LIMIT: u64 = 1 << 24;

/// How much is read of the end of what an agent printed.
const PRINTED_LIMIT: usize = 1 << 14;

/// `talks` says whether the user talks to the agent on a terminal. This reads the record.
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

/// Whether the agent can go on neither now nor later, because of its account, its agent, or its
/// record, unless a person changes the settings. An error that says nothing about them can be over
/// in a moment.
pub(crate) fn can_never_go_on(
    history: &History,
    accounts: &Accounts,
    config: &Config,
    talks: bool,
) -> bool {
    why_never(history, accounts, config, talks).is_some()
}

/// `None` if the agent can go on, now or later.
pub(crate) fn why_never(
    history: &History,
    accounts: &Accounts,
    config: &Config,
    talks: bool,
) -> Option<String> {
    let conversation = history.conversation();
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

/// [`check`], but an error that says nothing about the record itself, such as too many open files,
/// is the inner one.
fn look_for(
    conversation: Option<&Conversation>,
    agent: &config::Agent,
    talks: bool,
) -> Result<io::Result<()>, String> {
    let name = &agent.name;
    let Some(kind) = agent.kind else {
        return Err(format!(
            "the agent {name} has no `kind`, so nook does not know how to resume it"
        ));
    };
    let Some(resume) = kind.resume() else {
        let title = kind.title();
        return Err(format!("nook cannot resume a conversation of {title} yet"));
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

fn is_remembered(path: &Path, session: &str, resume: Resume) -> io::Result<bool> {
    let Some(file) = nook_agent::open_file(path)? else {
        return Ok(false);
    };
    (resume.remembers)(session, &mut BufReader::new(file.take(RECORD_LIMIT)))
}

/// The reason for the state of the task. `None` also if the record cannot be read now: the agent
/// then finds out itself.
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

/// For an agent that has failed without a word to nook. It can have printed that it does not know
/// the conversation, after the first `earlier` bytes in `logs`, which are not from this agent.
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

/// Where the record ends just before an agent goes on in it. `None` if it cannot be read, so that
/// nobody can tell later what the agent added.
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

pub(crate) fn ask(why: String) -> String {
    why + ANEW
}

/// For a user who wanted to resume `task`.
pub(crate) fn refuse(task: &Task, why: &str) -> Error {
    Error::other(refusal(task.id, task.state, why))
}

/// `talks` says whether the user talks to it.
pub(crate) fn resumed_by(history: &History, agent: &config::Agent, talks: bool) -> IfResumed {
    let left = { history.undelivered.last() }.filter(|_| agent.takes_prompt(talks));
    IfResumed {
        agent: agent.name.clone(),
        talks,
        prompt: left.map(str::to_owned),
    }
}

/// The agent of its last conversation, or of its last run if it had none.
pub(crate) fn agent_of<'a>(
    history: &History,
    config: &'a Config,
) -> Result<&'a config::Agent, Error> {
    let name = history.conversation().map(|it| it.agent.as_str());
    config.agent(name.or(history.agent()))
}

/// `config` reads the present settings, so that a user who corrected them can go on. It is called
/// only if the state of the task allows a resume.
pub(crate) fn if_resumed(
    task: &Task,
    history: &History,
    accounts: &Accounts,
    config: impl FnOnce() -> Result<Config, Error>,
) -> Result<IfResumed, String> {
    check_state(task.state)?;
    let config = config().map_err(|error| describe(&error))?;
    let talks = history.was_created_to_talk();
    let agent = agent_of(history, &config).map_err(|error| describe(&error))?;
    let checked = accounts.check(history.conversation(), &config.env);
    checked.map_err(|obstacle| why_not(obstacle, history.conversation(), agent, talks))?;
    check(history.conversation(), agent, talks)?;
    Ok(resumed_by(history, agent, talks))
}

/// What is new to an agent that goes on in the run that `events` end in. `None` if that run is
/// another one, or if the user says it on the terminal. `logs` is the log directory of the task.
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
