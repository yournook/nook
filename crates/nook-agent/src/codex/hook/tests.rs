use std::collections::BTreeMap;
use std::path::Path;

use serde_json::{Value, json};

use super::HOOK;
use crate::codex::Codex;
use crate::{Adapter as _, Arg, Conversation, Message, Operation, Said, Start, StartContext};

fn started(args: &[&str], home: Option<&str>) -> Result<Start, String> {
    let args: Vec<String> = args.iter().map(|&arg| arg.to_owned()).collect();
    let home = home.map(|home| ("CODEX_HOME".into(), home.into()));
    Codex.start(&StartContext {
        args: &args,
        sandbox: None,
        environment: &BTreeMap::from_iter(home),
        of_user: None,
        temporary: None,
        worktree: Path::new("/w"),
        // It can read them already, and `--add-dir` would let it write there.
        files: Path::new("/n/files"),
        nook: Path::new("/it's/nook"),
        conversation: Conversation::New("new"),
        talks: false,
    })
}

#[test]
fn the_hooks_are_all_that_is_added_and_only_the_question_blocks() {
    let start = started(&["exec", "--", "{prompt}"], None).unwrap();

    let hook = r#"type="command",command="'/it'\\''s/nook' hook codex",timeout=10"#;
    let nook = |arg: &str| Arg::Nook(arg.to_owned());
    let user = |arg: &str| Arg::User(arg.to_owned());
    assert_eq!(
        start.args,
        [
            user("exec"),
            nook("-c"),
            nook(&format!(
                r#"hooks.PreToolUse=[{{hooks=[{{{hook},onFailure="block"}}]}}]"#
            )),
            nook("-c"),
            nook(&format!("hooks.SessionStart=[{{hooks=[{{{hook}}}]}}]")),
            user("--"),
            user("{prompt}"),
        ]
    );
    assert!(start.env.is_empty());
    for arg in [&start.args[2], &start.args[4]] {
        let Arg::Nook(arg) = arg else { panic!() };
        assert!(arg.parse::<toml::Table>().is_ok(), "{arg}");
    }
}

/// Codex skips a hook that is not trusted without a word, so nothing may trust it but the
/// user.
#[test]
fn the_user_is_told_how_to_trust_the_hooks_and_nook_does_not_do_it() {
    for (home, config) in [
        (None, "~/.codex/config.toml"),
        (Some(""), "~/.codex/config.toml"),
        (Some("/c"), "/c/config.toml"),
    ] {
        let start = started(&["exec"], home).unwrap();
        let args = format!("{:?}", start.args);
        assert!(!args.contains("trust") && !args.contains("state"), "{args}");
        assert_eq!(
            start.if_unheard.unwrap(),
            format!(
                "Codex runs the hooks of nook only if you trust them: add the lines of \
                 /n/files/trust.toml to {config}"
            )
        );
        let [(name, text)] = start.files.as_slice() else {
            panic!("not one file: {:?}", start.files);
        };
        assert_eq!(name, "trust.toml");
        assert!(text.contains(config), "{text}");
        let lines: toml::Table = text.parse().unwrap();
        let state = lines["hooks"]["state"].as_table().unwrap();
        let keys: Vec<_> = state.keys().map(String::as_str).collect();
        assert_eq!(
            keys,
            [
                "/<session-flags>/config.toml:pre_tool_use:0:0",
                "/<session-flags>/config.toml:session_start:0:0",
            ]
        );
    }
}

#[test]
fn hooks_in_the_args_that_would_replace_those_of_nook_are_an_error() {
    for args in [
        ["exec", "-c", "hooks.PreToolUse=[]"].as_slice(),
        &["exec", "--config=hooks={}"],
    ] {
        let error = started(args, None).unwrap_err();
        assert!(error.contains("would replace the hooks of nook"), "{error}");
        assert!(error.contains("~/.codex/config.toml"), "{error}");
    }
    assert!(started(&["exec", "-c", "hooks.state={}"], None).is_ok());
    assert!(started(&["exec", "-c", "model=\"x\""], None).is_ok());
}

fn read_with(change: &Value) -> Result<Message, String> {
    let mut input = json!({
        "session_id": "s", "transcript_path": "/t/s.jsonl", "turn_id": "t", "cwd": "/w",
        "hook_event_name": "PreToolUse",
        "tool_name": "Bash", "tool_input": { "command": "ls" }, "tool_use_id": "call_0",
    });
    for (key, value) in change.as_object().unwrap() {
        input[key] = value.clone();
    }
    (HOOK.read)(input.to_string().as_bytes())
}

fn operation(change: &Value) -> Result<Operation, String> {
    match read_with(change)?.said {
        Said::Asks { operation, .. } => Ok(operation),
        said => panic!("it asks nothing: {said:?}"),
    }
}

#[test]
fn each_event_says_which_conversation_and_which_operation_it_is_about() {
    let asks = Said::Asks {
        call: Some("call_0".to_owned()),
        operation: Operation::Command {
            command: "ls".to_owned(),
        },
    };
    for (event, said) in [("PreToolUse", asks), ("SessionStart", Said::Started)] {
        let message = Message {
            session: Some("s".to_owned()),
            transcript: Some("/t/s.jsonl".into()),
            can_be_told: event == "PreToolUse",
            said,
        };
        assert_eq!(read_with(&json!({ "hook_event_name": event })), Ok(message));
    }
}

#[test]
fn an_agent_that_codex_started_does_not_name_the_conversation_of_the_task() {
    let message = read_with(&json!({ "agent_id": "a", "agent_type": "worker" })).unwrap();
    assert_eq!((message.session, message.transcript), (None, None));
    assert!(!message.can_be_told);
    assert!(matches!(message.said, Said::Asks { .. }));
}

#[test]
fn news_come_without_a_decision_about_the_operation() {
    let asks = read_with(&json!({})).unwrap();
    let told = (HOOK.inform)(&asks.said, "It is late.");
    assert_eq!((told.code, &*told.stderr), (0, ""));
    let output = json!({ "hookEventName": "PreToolUse", "additionalContext": "It is late." });
    let stdout: Value = serde_json::from_str(&told.stdout).unwrap();
    assert_eq!(stdout, json!({ "hookSpecificOutput": output }));
}

#[test]
fn every_tool_gets_the_common_form() {
    for (tool, input, expected) in [
        (
            "Bash",
            json!({ "command": "cat a" }),
            json!({ "kind": "command", "command": "cat a" }),
        ),
        (
            "spawn_agent",
            json!({ "any": "thing" }),
            json!({ "kind": "subagent", "description": "spawn_agent" }),
        ),
        (
            "new_shell",
            json!({ "command": "cat a" }),
            json!({ "kind": "command", "command": "cat a" }),
        ),
        (
            "new_tool",
            json!({ "id": 7 }),
            json!({ "kind": "other", "name": "new_tool", "input": { "id": 7 } }),
        ),
        (
            "mcp__box__run",
            json!({ "command": "ls" }),
            json!({ "kind": "other", "name": "mcp__box__run", "input": { "command": "ls" } }),
        ),
        (
            "mcp__db__drop",
            json!({ "id": 7 }),
            json!({ "kind": "other", "name": "mcp__db__drop", "input": { "id": 7 } }),
        ),
    ] {
        let operation = operation(&json!({ "tool_name": tool, "tool_input": input })).unwrap();
        assert_eq!(serde_json::to_value(operation).unwrap(), expected, "{tool}");
    }
}

fn patched(lines: &str, workspace: Option<&str>) -> Result<Vec<String>, String> {
    let patch = format!("*** Begin Patch\n{lines}\n*** End Patch");
    let change = json!({
        "tool_name": "apply_patch", "tool_input": { "command": patch },
        "workspace_cwd": workspace,
    });
    match operation(&change)? {
        Operation::Edit { paths } => Ok(paths),
        other => panic!("no edit: {other:?}"),
    }
}

#[test]
fn a_patch_names_every_file_that_it_changes() {
    let all = "*** Add File: new\n+*** Delete File: text\n*** Update File: /etc/old\n\
               *** Move to: ../moved\n@@\n-a\n+b\n*** End of File\n*** Delete File: ~/gone";
    assert_eq!(
        patched(all, None).unwrap(),
        ["/w/new", "/etc/old", "/w/../moved", "~/gone"]
    );
    // Codex may take such a line for a file or for text.
    let indented = "*** Update File: a\n  *** Delete File: b\n *** other";
    assert_eq!(patched(indented, None).unwrap(), ["/w/a", "/w/b"]);
    let add = "*** Add File: a";
    assert_eq!(patched(add, Some("/w/sub")).unwrap(), ["/w/a", "/w/sub/a"]);
    assert_eq!(patched(add, Some("/w")).unwrap(), ["/w/a"]);
}

#[test]
fn what_is_not_as_expected_is_an_error_and_no_guess() {
    let input = json!({ "tool_input": { "cmd": "ls" } });
    assert_eq!(
        operation(&input),
        Err("Codex sent a Bash without `command`".to_owned())
    );
    assert_eq!(
        patched("*** Add File: a\n*** Copy File: b", None),
        Err("Codex sent a patch with a line that nook does not know: *** Copy File: b".to_owned())
    );
    assert_eq!(
        patched("+a", None),
        Err("Codex sent a patch that names no file".to_owned())
    );
    for input in ["", "{}", r#"{"hook_event_name":"PermissionRequest"}"#] {
        let error = (HOOK.read)(input.as_bytes()).unwrap_err();
        assert!(
            error.starts_with("what Codex sent has an unknown form: "),
            "{input}: {error}"
        );
    }
}
