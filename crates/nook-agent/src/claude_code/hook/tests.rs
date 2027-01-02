use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use serde_json::{Value, json};

use super::{HOOK, start};
use crate::{
    Answer, Arg, Conversation, Message, Operation, OperationEnd, Refusal, Said, Start,
    StartContext, Told,
};

const NEW: &str = "0a218508-f669-482b-ad25-ea58910aeb76";

fn started(args: &[&str], worktree: &Path) -> Result<Start, String> {
    started_for(false, args, worktree)
}

fn started_for(talks: bool, args: &[&str], worktree: &Path) -> Result<Start, String> {
    let args: Vec<String> = args.iter().map(|&arg| arg.to_owned()).collect();
    start(&StartContext {
        args: &args,
        sandbox: None,
        environment: &BTreeMap::new(),
        of_user: None,
        temporary: None,
        worktree,
        files: Path::new("/n/files"),
        nook: Path::new("/it's/nook"),
        conversation: Conversation::New(NEW),
        talks,
    })
}

#[track_caller]
fn settings(args: &[&str], worktree: &Path) -> (Vec<String>, Value) {
    let start = started(args, worktree).unwrap();
    let (added, others) = start.args.split_at(4);
    let nook = |arg: &str| Arg::Nook(arg.to_owned());
    let expected = ["--settings", "/n/files/settings.json", "--session-id", NEW];
    assert_eq!(added, expected.map(nook));
    assert_eq!(start.session.as_deref(), Some(NEW));
    assert!(start.env.is_empty());
    let others = others.iter().map(|arg| match arg {
        Arg::User(arg) => arg.clone(),
        Arg::Nook(arg) => panic!("{arg} is not from the user"),
    });
    let [(name, text)] = start.files.as_slice() else {
        panic!("not one file: {:?}", start.files);
    };
    assert_eq!(name, "settings.json");
    (others.collect(), serde_json::from_str(text).unwrap())
}

/// It has to block if it fails, and to name nook by its path.
fn hook() -> Value {
    json!({ "matcher": "*", "hooks": [{
        "type": "command",
        "command": r"'/it'\''s/nook' hook claude-code",
        "timeout": 10,
        "onFailure": "block",
    }] })
}

/// Those that only tell Nook something must not block the agent.
fn with_reports(mut hooks: Value) -> Value {
    let mut report = hook();
    report.as_object_mut().unwrap().remove("matcher");
    let command = report["hooks"][0].as_object_mut().unwrap();
    command.remove("onFailure");
    for event in ["SessionStart", "PostToolUse", "PostToolUseFailure"] {
        hooks[event] = json!([report]);
    }
    hooks
}

#[test]
fn the_hooks_are_all_that_is_added_to_an_agent_without_settings() {
    let args = ["--print", "--", "{prompt}", "--settings", "x"];
    let expected = json!({ "hooks": with_reports(json!({ "PreToolUse": [hook()] })) });
    assert_eq!(
        settings(&args, Path::new("/w")),
        (args.map(str::to_owned).to_vec(), expected)
    );
}

/// docs/security-model.md#an-answer-in-a-conversation
#[test]
fn an_agent_asks_for_the_answer_of_a_person_only_in_a_conversation() {
    for talks in [false, true] {
        let start = started_for(talks, &[], Path::new("/w")).unwrap();
        let settings: Value = serde_json::from_str(&start.files[0].1).unwrap();
        for event in ["PermissionRequest", "UserPromptSubmit", "Stop", "Interrupt"] {
            let hooks = settings["hooks"][event].as_array();
            assert_eq!(hooks.is_some(), talks, "{event}");
            for hook in hooks.into_iter().flatten() {
                let hook = &hook["hooks"][0];
                // The terminal has to go on without nook.
                assert!(hook.get("onFailure").is_none(), "{hook}");
                let command = hook["command"].as_str().unwrap();
                assert!(command.contains(" --in-conversation"), "{command}");
            }
        }
    }
}

#[test]
fn the_hook_is_added_to_the_last_settings_of_the_user() {
    let own = json!({
        "model": "haiku",
        "hooks": { "Stop": [1], "PreToolUse": [{ "matcher": "Bash" }] },
    });
    let mut both = own.clone();
    both["hooks"]["PreToolUse"] = json!([{ "matcher": "Bash" }, hook()]);
    both["hooks"] = with_reports(both["hooks"].take());
    let worktree = std::env::temp_dir().join(format!("nook-settings-{}", std::process::id()));
    fs::create_dir_all(&worktree).unwrap();
    fs::write(worktree.join("own.json"), own.to_string()).unwrap();
    let (inline, joined) = (format!(" {own}"), format!("--settings={own}"));
    for args in [
        ["--settings", "{}", "--settings", &inline, "--print"].as_slice(),
        &["--settings", "gone.json", &joined, "--print"],
        &["--print", "--settings", "own.json"],
    ] {
        let expected = (vec!["--print".to_owned()], both.clone());
        assert_eq!(settings(args, &worktree), expected, "{args:?}");
    }
    fs::remove_dir_all(&worktree).unwrap();
}

#[test]
fn settings_that_would_turn_the_hook_off_are_an_error() {
    for (args, reason) in [
        (["--settings"].as_slice(), "has no value"),
        (
            &["--settings", "gone.json"],
            "could not read its settings /w/gone.json: ",
        ),
        (
            &["--settings", "{"],
            "the settings in its args are not a JSON object: ",
        ),
        (
            &["--settings", r#"{"hooks":[]}"#],
            "`hooks` in its settings is not an object",
        ),
        (
            &["--settings", r#"{"hooks":{"PreToolUse":{}}}"#],
            "`hooks.PreToolUse` in its settings is not a list",
        ),
        (
            &["--settings", r#"{"hooks":{"SessionStart":{}}}"#],
            "`hooks.SessionStart` in its settings is not a list",
        ),
    ] {
        let error = started(args, Path::new("/w")).unwrap_err();
        assert!(error.contains(reason), "{args:?}: {error}");
    }
}

fn read(tool: &str, input: &Value) -> Result<Operation, String> {
    let input = json!({
        "session_id": "s", "cwd": "/w", "hook_event_name": "PreToolUse",
        "tool_name": tool, "tool_input": input,
    });
    match (HOOK.read)(input.to_string().as_bytes())?.said {
        Said::Asks { operation, .. } => Ok(operation),
        said => panic!("it asks nothing: {said:?}"),
    }
}

#[test]
fn every_event_says_which_conversation_and_which_operation_it_is_about() {
    let ended = |end| Said::Ended {
        call: "t1".to_owned(),
        end,
    };
    let asks = Said::Asks {
        call: Some("t1".to_owned()),
        operation: Operation::Read {
            path: "/w/a".to_owned(),
        },
    };
    let prompted = Said::Prompted {
        text: "Go on.".to_owned(),
    };
    let turn_ended = |is_broken_off| Said::TurnEnded { is_broken_off };
    for (event, said) in [
        ("SessionStart", Said::Started),
        ("PreToolUse", asks),
        ("PostToolUse", ended(OperationEnd::Succeeded)),
        ("PostToolUseFailure", ended(OperationEnd::Failed)),
        ("UserPromptSubmit", prompted),
        ("Stop", turn_ended(false)),
        ("Interrupt", turn_ended(true)),
    ] {
        let input = json!({
            "session_id": "s", "transcript_path": "/t/s.jsonl", "cwd": "/w",
            "hook_event_name": event, "tool_name": "Read",
            "tool_input": { "file_path": "/w/a" }, "tool_use_id": "t1",
            "tool_response": "the content", "prompt": "Go on.",
        });
        let message = Message {
            session: Some("s".to_owned()),
            transcript: Some("/t/s.jsonl".into()),
            can_be_told: event.starts_with("Post"),
            said,
        };
        assert_eq!(
            (HOOK.read)(input.to_string().as_bytes()),
            Ok(message),
            "{event}"
        );
    }
}

#[test]
fn only_the_agent_of_the_task_can_be_told_something() {
    for (agent, can_be_told) in [(json!(null), true), (json!("a1"), false)] {
        let input = json!({
            "session_id": "s", "cwd": "/w", "hook_event_name": "PostToolUse",
            "tool_use_id": "t1", "agent_id": agent,
        });
        let message = (HOOK.read)(input.to_string().as_bytes()).unwrap();
        assert_eq!(message.can_be_told, can_be_told, "{agent}");
    }
}

#[test]
fn news_come_next_to_the_result_and_decide_nothing() {
    let ended = |end| Said::Ended {
        call: "t1".to_owned(),
        end,
    };
    for (end, event) in [
        (OperationEnd::Succeeded, "PostToolUse"),
        (OperationEnd::Failed, "PostToolUseFailure"),
    ] {
        let told = (HOOK.inform)(&ended(end), "It is \"late\".");
        assert_eq!((told.code, &*told.stderr), (0, ""));
        let output = json!({ "hookEventName": event, "additionalContext": "It is \"late\"." });
        let stdout: Value = serde_json::from_str(&told.stdout).unwrap();
        assert_eq!(stdout, json!({ "hookSpecificOutput": output }));
    }
    let too_early = (HOOK.inform)(&Said::Started, "It is late.");
    assert_eq!(too_early, Told::default());
}

#[test]
fn what_is_kept_of_an_operation_has_no_input_and_no_long_text() {
    let other = read("mcp__fs__write", &json!({ "content": "new" })).unwrap();
    assert_eq!(
        serde_json::to_value(other.to_keep()).unwrap(),
        json!({ "kind": "other", "name": "mcp__fs__write" })
    );
    let long = format!("/{}", "é".repeat(4096));
    let kept = format!("/{}…", "é".repeat(4095));
    for (tool, field, kind) in [
        ("Bash", "command", "command"),
        ("Write", "file_path", "edit"),
        ("Read", "file_path", "read"),
        ("WebFetch", "url", "web"),
        ("Agent", "description", "subagent"),
        ("Skill", "skill", "skill"),
        (&long, "any", "other"),
    ] {
        let operation = read(tool, &json!({ field: long })).unwrap();
        assert_eq!(operation.to_keep().describe(), (kind, kept.clone()));
    }
}

#[test]
fn every_tool_gets_the_common_form() {
    let grep = json!({ "pattern": "hi", "path": "/w/src", "-n": true });
    let mcp = json!({ "id": 7 });
    for (tool, input, expected) in [
        (
            "Bash",
            json!({ "command": "echo hi", "description": "Print hi" }),
            json!({ "kind": "command", "command": "echo hi" }),
        ),
        (
            "Edit",
            json!({ "file_path": "/w/a", "old_string": "a", "new_string": "b" }),
            json!({ "kind": "edit", "paths": ["/w/a"] }),
        ),
        (
            "Write",
            json!({ "file_path": "/w/b", "content": "new" }),
            json!({ "kind": "edit", "paths": ["/w/b"] }),
        ),
        (
            "Write",
            json!({ "file_path": "../b", "content": "new" }),
            json!({ "kind": "edit", "paths": ["/w/../b"] }),
        ),
        (
            "Write",
            json!({ "file_path": "~/b", "content": "new" }),
            json!({ "kind": "edit", "paths": ["~/b"] }),
        ),
        (
            "NotebookEdit",
            json!({ "notebook_path": "/w/c.ipynb", "new_source": "1" }),
            json!({ "kind": "edit", "paths": ["/w/c.ipynb"] }),
        ),
        (
            "Read",
            json!({ "file_path": "/w/a" }),
            json!({ "kind": "read", "path": "/w/a" }),
        ),
        ("Grep", grep, json!({ "kind": "read", "path": "/w/src" })),
        (
            "Glob",
            json!({ "pattern": "*" }),
            json!({ "kind": "read", "path": "/w" }),
        ),
        (
            "WebFetch",
            json!({ "url": "https://example.com", "prompt": "p" }),
            json!({ "kind": "web", "target": "https://example.com" }),
        ),
        (
            "WebSearch",
            json!({ "query": "example" }),
            json!({ "kind": "web", "target": "example" }),
        ),
        (
            "Agent",
            json!({ "description": "Look", "prompt": "p", "subagent_type": "x" }),
            json!({ "kind": "subagent", "description": "Look" }),
        ),
        (
            "Skill",
            json!({ "skill": "hello" }),
            json!({ "kind": "skill", "name": "hello" }),
        ),
        (
            "Monitor",
            json!({ "description": "Wait", "timeout_ms": 1000, "command": "git push" }),
            json!({ "kind": "command", "command": "git push" }),
        ),
        (
            "NewShell",
            json!({ "command": "echo hi" }),
            json!({ "kind": "command", "command": "echo hi" }),
        ),
        (
            "NewShell",
            json!({ "command": ["ls"] }),
            json!({ "kind": "other", "name": "NewShell", "input": { "command": ["ls"] } }),
        ),
        (
            "TodoWrite",
            json!({ "todos": [] }),
            json!({ "kind": "other", "name": "TodoWrite", "input": { "todos": [] } }),
        ),
        (
            "mcp__box__run",
            json!({ "command": "ls" }),
            json!({ "kind": "other", "name": "mcp__box__run", "input": { "command": "ls" } }),
        ),
        (
            "mcp__db__drop",
            mcp.clone(),
            json!({ "kind": "other", "name": "mcp__db__drop", "input": mcp }),
        ),
    ] {
        let operation = read(tool, &input).unwrap();
        assert_eq!(serde_json::to_value(operation).unwrap(), expected, "{tool}");
    }
}

#[test]
fn what_is_not_as_expected_is_an_error_and_no_guess() {
    assert_eq!(
        read("Bash", &json!({ "cmd": "ls" })),
        Err("Claude Code sent a Bash without `command`".to_owned())
    );
    assert_eq!(
        read("Grep", &json!({ "path": 7 })),
        Err("Claude Code sent a Grep without `path`".to_owned())
    );
    let nameless = r#"{"hook_event_name":"PreToolUse","cwd":"/w","tool_input":{}}"#;
    for input in ["", "{", "{}", r#"{"hook_event_name":"Setup"}"#, nameless] {
        let error = (HOOK.read)(input.as_bytes()).unwrap_err();
        assert!(
            error.starts_with("what Claude Code sent has an unknown form: "),
            "{input}: {error}"
        );
    }
}

#[test]
fn a_refusal_blocks_with_its_reason_and_an_allowed_operation_gets_no_permission() {
    let refusal = Refusal {
        reason: "It leaves the machine.".to_owned(),
        instead: "Commit it.".to_owned(),
    };
    let refused = Told {
        code: 2,
        stdout: String::new(),
        stderr: "It leaves the machine. Commit it.\n".to_owned(),
    };
    assert_eq!((HOOK.tell)(&Answer::Refuse(refusal)), refused);
    assert_eq!((HOOK.tell)(&Answer::Allow), Told::default());
}
