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
const PROMPT: &str = "{prompt}";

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
mod tests {
    use std::collections::BTreeMap;
    use std::fs;
    use std::os::unix::fs::symlink;
    use std::path::PathBuf;

    use super::RESUME;
    use crate::codex::Codex;
    use crate::{Adapter as _, Arg, Conversation, Sandbox, Start, StartContext};

    const ID: &str = "01a29e0c-5d64-7c90-9f6f-98bbdb8f58d0";

    fn owned(args: &[&str]) -> Vec<String> {
        args.iter().map(|&arg| arg.to_owned()).collect()
    }

    fn start(args: &[&str], conversation: Conversation<'_>) -> Result<Start, String> {
        Codex.start(&StartContext {
            args: &owned(args),
            sandbox: None,
            environment: &BTreeMap::from([("HOME".into(), "/home/me".into())]),
            temporary: None,
            worktree: "/w".as_ref(),
            reads: &[],
            files: "/n/files".as_ref(),
            nook: "/nook".as_ref(),
            conversation,
            before_end: None,
        })
    }

    /// The arguments with which an agent with `args` goes on, without the hooks. What Nook added
    /// has a `+` in front.
    fn resumed(args: &[&str]) -> Vec<String> {
        let start = start(args, Conversation::Resumed(ID)).unwrap();
        assert_eq!(start.session.as_deref(), Some(ID));
        assert!(start.printed.is_none());
        let args = start.args.into_iter().map(|arg| match arg {
            Arg::Nook(arg) => format!("+{arg}"),
            Arg::User(arg) => arg,
        });
        let mut args: Vec<_> = args.collect();
        let hooks = args.iter().position(|arg| arg == "+-c").unwrap();
        args.drain(hooks..hooks + 4);
        args
    }

    #[test]
    fn it_goes_on_with_the_id_behind_all_options_and_in_front_of_the_prompt() {
        let id = format!("+{ID}");
        let sandbox = ["--sandbox", "workspace-write"];
        for end in [&["--", "{prompt}"][..], &["{prompt}"], &["--"], &[]] {
            let exec = [&["exec", "--json"][..], &sandbox, end].concat();
            let expected = [&["exec", "--json"][..], &sandbox, &["+resume", &id], end].concat();
            assert_eq!(resumed(&exec), expected);
            let talk = [&sandbox[..], end].concat();
            let expected = [&["+--no-daemon"][..], &sandbox, &["+resume", &id], end].concat();
            assert_eq!(resumed(&talk), expected);
        }
    }

    #[test]
    fn a_new_conversation_has_no_id_yet() {
        let start = start(&["exec", "--", "{prompt}"], Conversation::New(ID)).unwrap();
        assert_eq!(start.session, None);
        assert!(!start.args.contains(&Arg::Nook("resume".to_owned())));
    }

    #[test]
    fn it_cannot_go_on_if_its_args_leave_open_what_would_happen() {
        let check =
            |args: &[&str], sandbox: Option<&Sandbox>| (RESUME.check)(&owned(args), sandbox, ID);
        let good = ["exec", "-s", "read-only", "--", "{prompt}"];
        assert_eq!(check(&good, None), Ok(()));
        assert_eq!(check(&good, Some(&Sandbox::default())), Ok(()));
        for bypass in ["--yolo", "--dangerously-bypass-approvals-and-sandbox"] {
            assert_eq!(check(&["exec", bypass], None), Ok(()));
        }
        let prompt = ["-s", "read-only", "--", "resume"];
        assert_eq!(check(&prompt, None), Ok(()), "it is no option");

        for own in ["resume", "fork", "review", "--last", "--ephemeral"] {
            let error = check(&["exec", "-s", "read-only", own], None).unwrap_err();
            let says = format!("its args have {own}, so they decide");
            assert!(error.starts_with(&says), "{error}");
        }
        for args in [&["exec", "--", "{prompt}"][..], &["exec", "--", "--yolo"]] {
            let error = check(args, None).unwrap_err();
            assert!(error.contains("no `--sandbox`"), "{error}");
        }
        let hosts = Sandbox {
            hosts: owned(&["a.io"]),
            ..Sandbox::default()
        };
        let error = check(&good, Some(&hosts)).unwrap_err();
        assert!(error.contains("`sandbox_hosts`"), "{error}");
        for end in [
            &["{prompt}", "--json"][..],
            &["do {prompt}"],
            &["{prompt}", "{prompt}"],
        ] {
            let args = [&["exec", "-s", "read-only"][..], end].concat();
            let error = check(&args, None).unwrap_err();
            assert!(error.contains("put \"--\" behind them"), "{error}");
        }
    }

    /// Codex would start a new conversation with any of them.
    #[test]
    fn nothing_but_a_uuid_becomes_an_argument() {
        for id in ["", "fake", "--last", "01a29e0c-5d64-7c90-9f6f-98bbdb8f58d"] {
            let args = ["exec", "-s", "read-only"];
            let error = start(&args, Conversation::Resumed(id)).unwrap_err();
            assert!(error.contains("is not one of Codex"), "{id}: {error}");
        }
    }

    #[test]
    fn the_id_is_in_the_first_line_that_codex_prints_as_json() {
        let new = |args: &[&str]| start(args, Conversation::New(ID)).unwrap().printed;
        let printed = new(&["exec", "--json", "--", "{prompt}"]).unwrap();
        assert_eq!(printed.records, PathBuf::from("/home/me/.codex/sessions"));
        for args in [&["exec"][..], &["exec", "--", "--json"]] {
            assert!(new(args).is_none(), "{args:?}");
        }
        let started = |kind: &str, id: &str| {
            let line = serde_json::json!({ "type": kind, "thread_id": id });
            (printed.session)(line.to_string().as_bytes())
        };
        assert_eq!(started("thread.started", ID).as_deref(), Some(ID));
        assert_eq!(started("turn.started", ID), None);
        assert_eq!(started("thread.started", "--last"), None);
        for line in ["", ID, r#"{"type":"thread.started"}"#] {
            assert_eq!((printed.session)(line.as_bytes()), None, "{line}");
        }
    }

    /// A directory that goes with the test.
    struct Records(PathBuf);

    impl Records {
        /// Makes the file `name` in the directory of `day`.
        fn add(&self, day: &str, name: &str) -> PathBuf {
            let dir = self.0.join(day);
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join(name), "").unwrap();
            dir.join(name)
        }
    }

    impl Drop for Records {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a_new_record_is_a_file_with_the_id_in_one_of_the_newest_two_days() {
        let printed = start(&["exec", "--json"], Conversation::New(ID)).unwrap();
        let record = printed.printed.unwrap().record;
        let root = format!("nook-codex-records-{}", std::process::id());
        let records = Records(std::env::temp_dir().join(root));
        let name = format!("rollout-2026-12-31T23-59-59-{ID}.jsonl");
        let find = || record(&records.0, ID);
        assert_eq!(find(), None);

        let old = records.add("2026/12/31", &name);
        assert_eq!(find(), Some(old.clone()));
        let another = ID.replace('0', "1");
        for other in [
            format!("rollout-1-{another}.jsonl"),
            format!("rollout-1-{ID}.jsonl.zst"),
            format!("copy-{ID}.jsonl"),
        ] {
            records.add("2027/01/01", &other);
        }
        symlink(&old, records.0.join("2027/01/01").join(&name)).unwrap();
        assert_eq!(find(), Some(old));
        records.add("2027/01/02", "other");
        assert_eq!(find(), None);
        let new = records.add("2027/01/02", &name);
        assert_eq!(find(), Some(new));
    }

    #[test]
    fn a_record_begins_with_the_data_of_this_conversation() {
        let first = |kind: &str, id: &str| {
            serde_json::json!({ "type": kind, "payload": { "id": id } }).to_string()
        };
        let (meta, said) = (first("session_meta", ID), first("response_item", ID));
        for (record, expected) in [
            (meta.clone(), true),
            (format!("{meta}\n{said}\ncut o"), true),
            (format!("{said}\n{meta}"), false),
            (first("session_meta", "another"), false),
            (ID.to_owned(), false),
            (String::new(), false),
        ] {
            let remembers = (RESUME.remembers)(ID, &mut record.as_bytes());
            assert_eq!(remembers.unwrap(), expected, "{record}");
        }
    }

    #[test]
    fn a_conversation_is_lost_only_if_codex_says_so_about_this_one() {
        let is_lost = |printed: &str| (RESUME.is_lost)(ID, printed.as_bytes());
        for says in [
            "Error: thread/resume: thread/resume failed: no rollout found for thread id <ID> \
             (code -32600)",
            "No saved session found with ID <ID>.",
        ] {
            assert!(is_lost(&says.replace("<ID>", ID)), "{says}");
            assert!(!is_lost(&says.replace("<ID>", "another")), "{says}");
        }
        assert!(!is_lost("Error: 401 Unauthorized"));
    }
}
