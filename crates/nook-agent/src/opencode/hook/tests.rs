use serde_json::{Value, json};

use super::HOOK;
use crate::{Message, Operation, Said};

fn read(input: &Value) -> Result<Message, String> {
    (HOOK.read)(input.to_string().as_bytes())
}

fn operation(tool: &str, input: &Value) -> Result<Operation, String> {
    let message = read(&json!({
        "event": "execute.before", "session": "ses_1", "cwd": "/w", "id": "call_0",
        "tool": tool, "input": input,
    }))?;
    assert_eq!(message.session.as_deref(), Some("ses_1"));
    match message.said {
        Said::Asks { call, operation } => {
            assert_eq!(call.as_deref(), Some("call_0"));
            Ok(operation)
        }
        said => panic!("it asks nothing: {said:?}"),
    }
}

#[test]
fn the_start_says_nothing_about_the_conversation() {
    let started = Message {
        session: None,
        transcript: None,
        can_be_told: false,
        said: Said::Started,
    };
    assert_eq!(read(&json!({ "event": "started" })), Ok(started));
}

#[test]
fn only_the_agent_of_the_task_can_be_told_something() {
    for (is_main, can_be_told) in [(json!(true), true), (json!(false), false)] {
        let message = read(&json!({
            "event": "execute.before", "session": "ses_1", "is_main": is_main, "cwd": "/w",
            "tool": "shell", "input": { "command": "ls" },
        }));
        let message = message.unwrap();
        assert_eq!(message.can_be_told, can_be_told);
        let told = (HOOK.inform)(&message.said, "It is late.");
        assert_eq!(
            (told.code, &*told.stdout, &*told.stderr),
            (0, "It is late.", "")
        );
    }
}

#[test]
fn every_tool_gets_the_common_form() {
    for (tool, input, expected) in [
        (
            "shell",
            json!({ "command": "ls", "workdir": "/x" }),
            json!({ "kind": "command", "command": "ls" }),
        ),
        (
            "write",
            json!({ "path": "a", "content": "x" }),
            json!({ "kind": "edit", "paths": ["/w/a"] }),
        ),
        (
            "edit",
            json!({ "path": "/a", "oldString": "x", "newString": "y" }),
            json!({ "kind": "edit", "paths": ["/a"] }),
        ),
        (
            "read",
            json!({ "path": "../a" }),
            json!({ "kind": "read", "path": "/w/../a" }),
        ),
        (
            "webfetch",
            json!({ "url": "https://example.com", "format": "text" }),
            json!({ "kind": "web", "target": "https://example.com" }),
        ),
        (
            "subagent",
            json!({ "agent": "general", "description": "Look", "prompt": "p" }),
            json!({ "kind": "subagent", "description": "Look" }),
        ),
        (
            "grep",
            json!({ "pattern": "x" }),
            json!({ "kind": "other", "name": "grep", "input": { "pattern": "x" } }),
        ),
        (
            "glob",
            json!({ "pattern": "*" }),
            json!({ "kind": "other", "name": "glob", "input": { "pattern": "*" } }),
        ),
    ] {
        let operation = operation(tool, &input).unwrap();
        assert_eq!(serde_json::to_value(operation).unwrap(), expected, "{tool}");
    }
}

/// Nook takes only a tool with such a name for one that can change a branch.
#[test]
fn a_tool_that_is_not_known_counts_as_one_of_an_mcp_server() {
    for (tool, name) in [
        ("github_push_files", "mcp__github_push_files"),
        ("mcp__db__drop", "mcp__db__drop"),
    ] {
        let input = json!({ "id": 7, "command": "gh" });
        let expected = Operation::Other {
            name: name.to_owned(),
            input: input.clone(),
        };
        assert_eq!(operation(tool, &input), Ok(expected));
    }
}

#[test]
fn what_is_not_as_expected_is_an_error_and_no_guess() {
    for (tool, field) in [
        ("shell", "command"),
        ("write", "path"),
        ("edit", "path"),
        ("read", "path"),
        ("webfetch", "url"),
        ("subagent", "description"),
    ] {
        assert_eq!(
            operation(tool, &json!({ "filePath": "/a", field: 1 })),
            Err(format!("OpenCode sent a {tool} without `{field}`"))
        );
    }
    for tool in ["patch", "apply_patch"] {
        let error = operation(tool, &json!({ "path": "a" })).unwrap_err();
        assert!(error.contains("so use `edit` or `write`"), "{error}");
    }
    for input in ["", "{}", r#"{"event":"execute.after"}"#] {
        let error = (HOOK.read)(input.as_bytes()).unwrap_err();
        assert!(
            error.starts_with("what OpenCode sent has an unknown form: "),
            "{input}: {error}"
        );
    }
}
