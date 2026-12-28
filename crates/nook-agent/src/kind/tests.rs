use super::Kind;
use crate::{Adapter, Sandbox};

#[test]
fn a_kind_is_its_name_and_an_unknown_one_lists_those_that_there_are() {
    let kind: Kind = "claude-code".parse().unwrap();
    assert_eq!(serde_json::to_value(kind).unwrap(), "claude-code");
    let read: Kind = serde_json::from_value("claude-code".into()).unwrap();
    assert_eq!(read, kind);
    assert_eq!(format!("{kind:?}"), "Kind(\"claude-code\")");
    for name in ["claude", "Claude-Code", ""] {
        let expected = format!(
            "unknown kind {name:?}, expected one of: \"claude-code\", \"codex\", \"opencode\"; \
             an agent of any other kind has no `kind`"
        );
        assert_eq!(name.parse::<Kind>().unwrap_err().to_string(), expected);
        let error = serde_json::from_value::<Kind>(name.into()).unwrap_err();
        assert_eq!(error.to_string(), expected);
    }
}

#[test]
fn only_a_kind_that_prints_messages_for_programs_finds_one_in_its_output() {
    for kind in Kind::all().filter(|kind| kind.name() != "codex") {
        assert_eq!(kind.last_message(b"Done.\n"), None, "{kind:?}");
    }
}

#[test]
fn homes_share_no_login_no_conversation_and_nothing_about_the_account() {
    let private = [
        // Claude Code
        ".claude.json",
        ".credentials.json",
        "history.jsonl",
        "projects",
        "sessions",
        // Codex
        "auth.json",
        "archived_sessions",
        // OpenCode
        "opencode.db",
    ];
    let mut names = Vec::new();
    for kind in Kind::all() {
        let Some(login) = kind.login() else { continue };
        names.push(kind.name());
        for name in login.shared {
            assert!(!private.contains(name), "{kind:?}: {name}");
            // One entry of the home itself, so that a link in it leads nowhere else.
            assert!(!name.contains('/') && *name != "..", "{kind:?}: {name}");
        }
        assert_eq!(login.variables().next(), Some(login.home));
        assert_eq!(login.variables().count(), login.deciding.len() + 1);
    }
    assert_eq!(names, ["claude-code", "codex", "opencode"]);
}

#[test]
fn the_agents_that_sign_out_themselves_work_with_every_argument_and_version() {
    for (name, args) in [
        ("claude-code", &["auth", "logout"][..]),
        ("codex", &["logout"]),
    ] {
        let login = name.parse::<Kind>().unwrap().login().unwrap();
        assert!(login.signs_out(), "{name}");
        assert_eq!(login.sign_out.args(), args);
        assert_eq!(login.sign_out.server(), None);
        assert_eq!((login.check_args)(&[]), Ok(()));
        assert!(login.check_version.is_none() && login.file.is_none());
    }
}

#[test]
fn only_the_installed_program_suggests_a_kind() {
    for (command, name) in [
        ("claude", "claude-code"),
        ("/opt/bin/claude", "claude-code"),
        ("codex", "codex"),
        ("opencode", "opencode"),
    ] {
        let kind = Kind::suggested(command).map(|kind| kind.name());
        assert_eq!(kind, Some(name), "{command}");
    }
    for command in [
        "other",
        "bin/claude",
        "./claude",
        "/opt/claude/run",
        "claude2",
        "",
    ] {
        assert_eq!(Kind::suggested(command), None, "{command}");
    }
}

#[derive(Debug)]
struct Other;

impl Adapter for Other {
    fn name(&self) -> &'static str {
        "other"
    }

    fn title(&self) -> &'static str {
        "Other"
    }

    fn program(&self) -> &'static str {
        "other"
    }

    fn settings(&self) -> &'static str {
        ".other"
    }

    fn template(&self, _: &[&str], _: &Sandbox) -> String {
        String::new()
    }
}

#[test]
fn kinds_are_told_apart_by_their_names() {
    assert_ne!(Kind::new(&Other), Kind::of_template());
    assert_eq!(Kind::new(&Other), Kind::new(&Other));
}
