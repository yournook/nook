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
        of_user: None,
        temporary: None,
        worktree: "/w".as_ref(),
        reads: &[],
        files: "/n/files".as_ref(),
        nook: "/nook".as_ref(),
        conversation,
        before_end: None,
        is_lead: false,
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
