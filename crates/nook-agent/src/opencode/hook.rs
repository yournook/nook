//! What `plugin.js` sends to `nook hook opencode`, see section 4.2 of `docs/agent-behavior.md`.
//!
//! `OpenCode` also has a hook after an operation, but the values of its status are not known, so
//! Nook does not say how an operation ended.

use serde::Deserialize;
use serde_json::Value;

use crate::operation::{path_in, tell_by_code};
use crate::{Hook, Message, Operation, Said};

pub(super) const HOOK: Hook = Hook {
    read,
    tell: tell_by_code,
};

/// How the names of the tools of MCP servers start in the common form.
const MCP: &str = "mcp__";

#[derive(Debug, Deserialize)]
struct Input {
    session: Option<String>,
    #[serde(flatten)]
    event: Event,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "event")]
enum Event {
    #[serde(rename = "started")]
    Started,
    #[serde(rename = "execute.before")]
    Before(Call),
}

#[derive(Debug, Deserialize)]
struct Call {
    cwd: String,
    id: Option<String>,
    tool: String,
    input: Value,
}

fn read(input: &[u8]) -> Result<Message, String> {
    let input: Input = serde_json::from_slice(input)
        .map_err(|error| format!("what OpenCode sent has an unknown form: {error}"))?;
    let said = match input.event {
        Event::Started => Said::Started,
        Event::Before(call) => Said::Asks {
            call: call.id.clone(),
            operation: operation(call)?,
        },
    };
    Ok(Message {
        session: input.session,
        transcript: None,
        said,
    })
}

/// The operation that `call` is about, in the common form.
fn operation(call: Call) -> Result<Operation, String> {
    let tool = call.tool;
    let field = |name: &str| {
        let value = call.input.get(name).and_then(Value::as_str);
        value
            .map(str::to_owned)
            .ok_or_else(|| format!("OpenCode sent a {tool} without `{name}`"))
    };
    let path = || field("path").map(|path| path_in(&call.cwd, &path));
    Ok(match tool.as_str() {
        "shell" => Operation::Command {
            command: field("command")?,
        },
        "write" | "edit" => Operation::Edit {
            paths: vec![path()?],
        },
        "read" => Operation::Read { path: path()? },
        "webfetch" => Operation::Web {
            target: field("url")?,
        },
        "subagent" => Operation::Subagent {
            description: field("description")?,
        },
        // It is not known how such a tool names its files, and one could be a file of Nook.
        "patch" | "apply_patch" => {
            return Err(format!(
                "it is not known which files a {tool} of OpenCode changes, so use `edit` or \
                 `write`"
            ));
        }
        // They only search. How they name the directory is not known.
        "glob" | "grep" => Operation::Other {
            name: tool,
            input: call.input,
        },
        // OpenCode does not mark the tools of MCP servers, so any other tool can be one. With
        // that name, Nook does not take a change of a branch for one that the user made. So a
        // `command` in its input need not be one of the shell either.
        _ => Operation::Other {
            name: if tool.starts_with(MCP) {
                tool
            } else {
                format!("{MCP}{tool}")
            },
            input: call.input,
        },
    })
}

#[cfg(test)]
mod tests {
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
            said: Said::Started,
        };
        assert_eq!(read(&json!({ "event": "started" })), Ok(started));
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
}
