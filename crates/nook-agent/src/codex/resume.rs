//! How Codex goes on in a conversation, see sections 2.6 and 6 of `docs/agent-behavior.md`.
//!
//! Codex chooses the ID. Nook gets it from the hook if the user trusts that, and otherwise from
//! the first line that `codex exec --json` prints.

use std::fs;
use std::io::{self, BufRead};
use std::path::{Path, PathBuf};

use serde::Deserialize;

use super::args::{self, SANDBOX};
use crate::options::take;
use crate::session::is_uuid;
use crate::{Conversation, Printed, Resume, Sandbox, StartContext};

pub(super) const RESUME: Resume = Resume {
    check,
    remembers,
    is_lost,
};

/// The arguments with which the user decides about the conversation.
const OWN: [&str; 5] = ["resume", "fork", "review", "--last", "--ephemeral"];

/// The arguments that turn the sandbox off, so that the one of an earlier run does not count.
const NO_SANDBOX: [&str; 2] = ["--dangerously-bypass-approvals-and-sandbox", "--yolo"];

/// What stands for the prompt in the arguments of the user.
pub(super) const PROMPT: &str = "{prompt}";

/// In how many of the newest directories a new record is looked for. Each has the records of one
/// day, and midnight can pass while Codex starts.
const DAYS: usize = 2;

/// The ID of the conversation in which an agent with the arguments `user` goes on, and what comes
/// behind its options, which is taken out of `user`. `None` for a new conversation.
pub(super) fn split(
    user: &mut Vec<String>,
    context: &StartContext<'_>,
) -> Result<Option<(String, Vec<String>)>, String> {
    let Conversation::Resumed(session) = context.conversation else {
        return Ok(None);
    };
    check(context.args, context.sandbox, session)?;
    let rest = user.split_off(end_of_options(user)?);
    Ok(Some((session.to_owned(), rest)))
}

/// How a new conversation says its ID without a hook, if it does.
pub(super) fn printed(context: &StartContext<'_>) -> Option<Printed> {
    let is_new = matches!(context.conversation, Conversation::New(_));
    let prints = is_new && options(context.args).any(|arg| arg == "--json");
    let home = args::absolute_home(context).filter(|_| prints)?;
    Some(Printed {
        session: started,
        record,
        records: home.join("sessions"),
    })
}

fn options(args: &[String]) -> impl Iterator<Item = &String> {
    args.iter().take_while(|&arg| arg != "--")
}

fn check(args: &[String], sandbox: Option<&Sandbox>, session: &str) -> Result<(), String> {
    if let Some(own) = options(args).find(|arg| OWN.contains(&arg.as_str())) {
        return Err(format!(
            "its args have {own}, so they decide about the conversation themselves"
        ));
    }
    // Codex takes anything else for a name, and starts a new conversation if it finds none.
    if !is_uuid(session) {
        return Err("the ID of its last conversation is not one of Codex".to_owned());
    }
    // Codex keeps the sandbox with the conversation, and the last run can have had a wider one.
    let has_none = options(args).any(|arg| NO_SANDBOX.contains(&arg.as_str()));
    if !has_none && take(&mut args.to_vec(), &SANDBOX)?.is_empty() {
        return Err(
            "its args have no `--sandbox`, and Codex would go on with the one of its last run"
                .to_owned(),
        );
    }
    if sandbox.is_some_and(|sandbox| !sandbox.hosts.is_empty()) {
        return Err(
            "its [[agent]] has `sandbox_hosts`, and nobody has tried whether Codex opens only \
             these when it goes on in a conversation"
                .to_owned(),
        );
    }
    end_of_options(args).map(|_| ())
}

/// Where `resume` goes in `args`: Codex takes no options behind it, and the prompt only there.
fn end_of_options(args: &[String]) -> Result<usize, String> {
    if let Some(end) = args.iter().position(|arg| arg == "--") {
        return Ok(end);
    }
    match args.iter().position(|arg| arg.contains(PROMPT)) {
        None => Ok(args.len()),
        Some(at) if args[at..] == [PROMPT] => Ok(at),
        Some(_) => Err(format!(
            "Nook cannot tell where the options in its args end: put \"--\" behind them, in front \
             of \"{PROMPT}\""
        )),
    }
}

/// The first line of a record, or of what Codex prints.
#[derive(Debug, Deserialize)]
struct Line {
    #[serde(rename = "type")]
    kind: String,
    thread_id: Option<String>,
}

/// The ID in the first line that Codex printed.
fn started(line: &[u8]) -> Option<String> {
    let line: Line = serde_json::from_slice(line).ok()?;
    let session = line.thread_id.filter(|id| is_uuid(id))?;
    (line.kind == "thread.started").then_some(session)
}

/// The record of the conversation `session`, which has just begun, below the directory `records`.
fn record(records: &Path, session: &str) -> Option<PathBuf> {
    let days = newest(records)
        .flat_map(|year| newest(&year))
        .flat_map(|month| newest(&month));
    let end = format!("-{session}.jsonl");
    days.take(DAYS).find_map(|day| {
        let mut files = fs::read_dir(day).ok()?.flatten();
        let file = files.find(|file| {
            let name = file.file_name();
            let name = name.to_string_lossy();
            name.starts_with("rollout-")
                && name.ends_with(&end)
                && file.file_type().is_ok_and(|kind| kind.is_file())
        });
        Some(file?.path())
    })
}

/// The directories in `dir`, the last by name first. Their names are numbers of one length.
fn newest(dir: &Path) -> impl Iterator<Item = PathBuf> + use<> {
    let entries = fs::read_dir(dir).into_iter().flatten().flatten();
    let dirs = entries.filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()));
    let mut dirs: Vec<_> = dirs.map(|entry| entry.path()).collect();
    dirs.sort();
    dirs.into_iter().rev()
}

/// Codex needs the first line of a record, which has the ID.
fn remembers(session: &str, record: &mut dyn BufRead) -> io::Result<bool> {
    let mut first = Vec::new();
    record.read_until(b'\n', &mut first)?;
    let line = serde_json::from_slice::<Line>(&first);
    let is_start = line.is_ok_and(|line| line.kind == "session_meta");
    Ok(is_start && String::from_utf8_lossy(&first).contains(session))
}

fn is_lost(session: &str, printed: &[u8]) -> bool {
    let printed = String::from_utf8_lossy(printed);
    let says = [
        format!("no rollout found for thread id {session}"),
        format!("No saved session found with ID {session}"),
    ];
    says.iter().any(|says| printed.contains(says))
}

#[cfg(test)]
mod tests;
