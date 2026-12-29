use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::time::Duration;

use serde_json::{Value, json};

use super::{HOOK, start};
use crate::{
    Answer, Arg, Conversation, Message, Operation, OperationEnd, Refusal, Said, Start,
    StartContext, Told,
};

const NEW: &str = "0a218508-f669-482b-ad25-ea58910aeb76";

fn started(args: &[&str], worktree: &Path) -> Result<Start, String> {
    started_and_asked(args, worktree, None)
}

/// Like [`started`], for an agent that asks before it ends if there is a limit for that.
fn started_and_asked(
    args: &[&str],
    worktree: &Path,
    before_end: Option<Duration>,
) -> Result<Start, String> {
    let args: Vec<String> = args.iter().map(|&arg| arg.to_owned()).collect();
    start(&StartContext {
        args: &args,
        sandbox: None,
        environment: &BTreeMap::new(),
        of_user: None,
        temporary: None,
        worktree,
        reads: &[],
        files: Path::new("/n/files"),
        nook: Path::new("/it's/nook"),
        conversation: Conversation::New(NEW),
        before_end,
        is_lead: false,
    })
}

#[test]
fn it_asks_before_it_ends_only_if_nook_wants_that_and_no_failure_keeps_it() {
    let own = r#"{"hooks":{"Stop":[1]}}"#;
    let hooks_at_end = |limit| {
        let start = started_and_asked(&["--settings", own], Path::new("/w"), limit).unwrap();
        let mut settings: Value = serde_json::from_str(&start.files[0].1).unwrap();
        settings["hooks"]["Stop"].take()
    };
    assert_eq!(hooks_at_end(None), json!([1]));
    let command = r"'/it'\''s/nook' hook claude-code --at-end --limit-ms 330000 || exit 1";
    let hook = json!({ "type": "command", "command": command, "timeout": 335 });
    assert_eq!(
        hooks_at_end(Some(Duration::from_secs(330))),
        json!([1, { "hooks": [hook] }])
    );
}

#[test]
fn an_agent_that_is_sent_back_gets_the_reason_as_json_with_code_0() {
    let refusal = Refusal {
        reason: "\"fmt\" failed.\n> a\n".to_owned(),
        instead: "Fix it.".to_owned(),
    };
    let told = HOOK.send_back.unwrap()(&refusal);
    assert_eq!((told.code, told.stderr.as_str()), (0, ""));
    let said: Value = serde_json::from_str(&told.stdout).unwrap();
    let reason = "\"fmt\" failed.\n> a\n\nFix it.";
    assert_eq!(said, json!({ "decision": "block", "reason": reason }));
}

/// The arguments of the user that are left, and the settings that Claude Code gets.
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

/// The hook of Nook. It has to block if it fails, and to name nook by its path.
fn hook() -> Value {
    json!({ "matcher": "*", "hooks": [{
        "type": "command",
        "command": r"'/it'\''s/nook' hook claude-code",
        "timeout": 10,
        "onFailure": "block",
    }] })
}

/// `hooks` with those that only tell Nook something. They must not block the agent.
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
        leaves_running: false,
    };
    let asks = Said::Asks {
        call: Some("t1".to_owned()),
        operation: Operation::Read {
            path: "/w/a".to_owned(),
        },
    };
    for (event, said) in [
        ("SessionStart", Said::Started),
        ("UserPromptSubmit", Said::Prompted),
        ("PreToolUse", asks),
        ("PostToolUse", ended(OperationEnd::Succeeded)),
        ("PostToolUseFailure", ended(OperationEnd::Failed)),
        ("Stop", Said::Ends { last_message: None }),
        ("StopFailure", Said::Ends { last_message: None }),
        ("Interrupt", Said::Interrupted),
    ] {
        let input = json!({
            "session_id": "s", "transcript_path": "/t/s.jsonl", "cwd": "/w",
            "hook_event_name": event, "tool_name": "Read",
            "tool_input": { "file_path": "/w/a" }, "tool_use_id": "t1",
            "tool_response": "the content", "prompt": "1 3",
        });
        let message = Message {
            session: Some("s".to_owned()),
            transcript: Some("/t/s.jsonl".into()),
            text: (said == Said::Prompted).then(|| "1 3".to_owned()),
            said,
        };
        assert_eq!(
            (HOOK.read)(input.to_string().as_bytes()),
            Ok(message),
            "{event}"
        );
    }
}

/// The daemon needs only what a person can choose with. A text that was cut off is never only numbers.
#[test]
fn a_message_goes_to_nook_only_with_its_beginning_and_also_without_a_text() {
    let long = "1".repeat(201);
    for (prompt, text) in [
        (json!("1".repeat(200)), Some("1".repeat(200))),
        (json!(long), Some("1".repeat(200) + "…")),
        (json!(1), None),
        (Value::Null, None),
    ] {
        let input = json!({ "hook_event_name": "UserPromptSubmit", "prompt": prompt });
        let message = (HOOK.read)(input.to_string().as_bytes()).unwrap();
        assert_eq!((message.text, message.said), (text, Said::Prompted));
    }
    let message = (HOOK.read)(br#"{"hook_event_name":"UserPromptSubmit"}"#).unwrap();
    assert_eq!((message.text, message.said), (None, Said::Prompted));
}

/// #644: such a command changes files after its call is over.
#[test]
fn a_call_that_is_over_says_whether_it_can_have_left_something_running() {
    let command = |text: &str| json!({ "command": text });
    let background = |value: bool| json!({ "command": "ls", "run_in_background": value });
    let none = Value::Null;
    for (tool, asked, response, expected) in [
        ("Bash", command("ls"), json!({ "stdout": "" }), false),
        ("Bash", background(false), none.clone(), false),
        ("Bash", background(true), none.clone(), true),
        (
            "Agent",
            json!({ "run_in_background": true }),
            none.clone(),
            true,
        ),
        (
            "Bash",
            command("ls"),
            json!({ "backgroundTaskId": "b1" }),
            true,
        ),
        (
            "Bash",
            command("ls"),
            json!({ "backgroundTaskId": null }),
            false,
        ),
        ("Monitor", command("ls"), none.clone(), true),
        ("Read", none.clone(), json!("a & b"), false),
        ("Bash", command("make && ls 2>&1 &> a"), none.clone(), false),
        ("Bash", command("ls <&3 |& cat"), none.clone(), false),
        ("Bash", command("make & ls"), none.clone(), true),
        ("Bash", command("make&"), none.clone(), true),
        ("Bash", command("& ls"), none.clone(), true),
    ] {
        for event in ["PostToolUse", "PostToolUseFailure"] {
            let input = json!({
                "session_id": "s", "hook_event_name": event, "tool_use_id": "t1",
                "tool_name": tool, "tool_input": asked, "tool_response": response,
            });
            let said = (HOOK.read)(input.to_string().as_bytes()).unwrap().said;
            let is_left = matches!(
                said,
                Said::Ended {
                    leaves_running: true,
                    ..
                }
            );
            assert_eq!(is_left, expected, "{input}");
        }
    }
    // What is missing says nothing.
    let input = json!({ "hook_event_name": "PostToolUse", "tool_use_id": "t1" });
    let said = (HOOK.read)(input.to_string().as_bytes()).unwrap().said;
    assert!(matches!(
        said,
        Said::Ended {
            leaves_running: false,
            ..
        }
    ));
}

#[test]
fn only_the_question_with_answers_to_choose_from_asks_the_user() {
    for (tool, asks) in [
        ("AskUserQuestion", true),
        ("Monitor", false),
        ("Bash", false),
    ] {
        let operation = read(tool, &json!({ "command": "ls" }));
        let question = read(tool, &json!({ "questions": [] }));
        assert!(!operation.unwrap().asks_user(), "{tool}: it is a command");
        assert_eq!(question.is_ok_and(|it| it.asks_user()), asks, "{tool}");
    }
}

/// Otherwise Nook could end a lead that waits for its other subagents.
#[test]
fn a_subagent_that_failed_does_not_end_the_turn_of_the_agent() {
    let input = json!({
        "session_id": "s", "hook_event_name": "StopFailure", "error": "rate_limit",
        "agent_id": "a09dbda1601451ebc", "agent_type": "general-purpose",
    });
    let said = (HOOK.read)(input.to_string().as_bytes()).unwrap().said;
    let needs_answer = false;
    assert_eq!(said, Said::Notifies { needs_answer });
}

#[test]
fn only_a_notification_for_a_permission_says_that_an_answer_is_needed() {
    for (kind, needs_answer) in [
        (json!("permission_prompt"), true),
        (json!("idle_prompt"), false),
        (json!(null), false),
        (json!(["permission_prompt"]), false),
    ] {
        let mut input = json!({
            "session_id": "s", "hook_event_name": "Notification",
            "message": "Claude needs your permission", "notification_type": kind,
        });
        let said = |input: &Value| (HOOK.read)(input.to_string().as_bytes()).unwrap().said;
        assert_eq!(said(&input), Said::Notifies { needs_answer }, "{kind}");
        input.as_object_mut().unwrap().remove("notification_type");
        let needs_answer = false;
        assert_eq!(said(&input), Said::Notifies { needs_answer });
    }
}

#[test]
fn an_agent_that_is_about_to_end_says_the_end_of_its_last_message() {
    let said = |message: Value| {
        let input = json!({
            "session_id": "s", "hook_event_name": "Stop", "stop_hook_active": false,
            "last_assistant_message": message,
        });
        match (HOOK.read)(input.to_string().as_bytes()).unwrap().said {
            Said::Ends { last_message } => last_message,
            said => panic!("it does not end: {said:?}"),
        }
    };
    assert_eq!(said(json!("I am done.")).as_deref(), Some("I am done."));
    // It is still sent back then.
    for unknown in [json!(null), json!([{ "text": "a" }])] {
        assert_eq!(said(unknown), None);
    }
    // The daemon refuses a request of more than 1 MiB.
    let long = "\u{1}".repeat(128 * 1024);
    let message = said(json!(format!("a{long}")));
    assert_eq!(message.as_deref(), Some(&*long));
    let sent = serde_json::to_string(&Said::Ends {
        last_message: message,
    });
    assert!(sent.unwrap().len() < 1024 * 1024);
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
