use std::path::Path;

use serde_json::{Value, json};

use crate::{Adapter as _, Arg, Conversation, LeadContext, LeadStart};

use super::super::ClaudeCode;

const ID: &str = "11111111-2222-4333-8444-555555555555";

fn start(args: &[&str], conversation: Conversation<'_>) -> Result<LeadStart, String> {
    start_in(&[], Some("about nook"), args, conversation)
}

fn start_in(
    also: &[&str],
    about: Option<&str>,
    args: &[&str],
    conversation: Conversation<'_>,
) -> Result<LeadStart, String> {
    let [also, args] = [also, args].map(|all| all.iter().map(|&one| one.to_owned()));
    let (also, args): (Vec<_>, Vec<_>) = (also.collect(), args.collect());
    ClaudeCode.lead(&LeadContext {
        args: &args,
        dir: Path::new("/repo"),
        files: Path::new("/files"),
        conversation,
        also: &also,
        about,
        asks_before: &["*nook* task approve *".to_owned()],
    })
}

fn settings(start: &LeadStart) -> Value {
    let [(name, text)] = &start.files[..] else {
        panic!("one file: {:?}", start.files);
    };
    assert_eq!(name, "settings.json");
    serde_json::from_str(text).unwrap()
}

#[test]
fn a_lead_has_what_the_person_wrote_with_rules_that_ask() {
    let start = start(&["--model", "opus"], Conversation::New(ID)).unwrap();

    let nook = |arg: &str| Arg::Nook(arg.to_owned());
    let user = |arg: &str| Arg::User(arg.to_owned());
    let expected = [
        nook("--append-system-prompt"),
        nook("about nook"),
        nook("--settings"),
        nook("/files/settings.json"),
        nook("--session-id"),
        nook(ID),
        user("--model"),
        user("opus"),
    ];
    assert_eq!(start.args, expected);
    assert_eq!(start.session.as_deref(), Some(ID));
    assert!(start.asks);
    let rules = json!({ "permissions": { "ask": ["Bash(*nook* task approve *)"] } });
    assert_eq!(settings(&start), rules);
}

#[test]
fn the_other_directories_end_before_what_the_person_wrote() {
    let start = start_in(&["/app", "/api"], None, &["hello"], Conversation::New(ID)).unwrap();

    let nook = ["--add-dir", "/app", "/api", "--settings"].map(|arg| Arg::Nook(arg.to_owned()));
    assert_eq!(start.args[..4], nook);
    assert_eq!(start.args.last(), Some(&Arg::User("hello".to_owned())));
}

#[test]
fn the_settings_in_the_arguments_stay() {
    let own = r#"{"model":"x","permissions":{"allow":["Bash(*)"],"ask":["Read"]}}"#;
    let start = start(&["--settings", own], Conversation::Resumed(ID)).unwrap();

    let expected = json!({
        "model": "x",
        "permissions": { "allow": ["Bash(*)"], "ask": ["Read", "Bash(*nook* task approve *)"] },
    });
    assert_eq!(settings(&start), expected);
    assert_eq!(start.args[4], Arg::Nook("--resume".to_owned()));
    assert_eq!(start.args.len(), 6);
}

#[test]
fn a_lead_that_never_asks_is_known() {
    let asks = |args: &[&str]| start(args, Conversation::New(ID)).unwrap().asks;

    assert!(!asks(&["--permission-mode", "dontAsk"]));
    assert!(!asks(&["--permission-mode=dontAsk"]));
    assert!(!asks(&["--print"]));
    assert!(!asks(&["-p"]));
    let mode = r#"{"permissions":{"defaultMode":"dontAsk"}}"#;
    assert!(!asks(&["--settings", mode]));
    // The option counts for more than the settings.
    assert!(asks(&["--settings", mode, "--permission-mode", "default"]));
    // The documentation says that an explicit rule asks there too.
    assert!(asks(&["--dangerously-skip-permissions"]));
    assert!(asks(&["--permission-mode", "auto"]));
    assert!(asks(&["--", "-p"]));
}

#[test]
fn settings_that_nobody_can_add_to_are_an_error() {
    let refused = |own: &str| start(&["--settings", own], Conversation::New(ID)).unwrap_err();

    assert_eq!(
        refused(r#"{"permissions":{"ask":"Bash"}}"#),
        "`permissions.ask` in its settings is not a list"
    );
    assert!(refused("{").contains("are not a JSON object"));
}
