//! What `plugin.js` sends to `nook hook opencode`, see section 4.2 of `docs/agent-behavior.md`.
//!
//! `OpenCode` also has a hook after an operation, but the values of its status are not known, so
//! Nook does not say how an operation ended.

use serde::Deserialize;
use serde_json::Value;

use super::OpenCode;
use crate::operation::{path_in, tell_by_code, text_of};
use crate::{Hook, MCP, Message, Operation, Said};

pub(super) const HOOK: Hook = Hook {
    read,
    tell: tell_by_code,
    is_often_silent: true,
    send_back: None,
    tell_more: None,
};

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
        text: None,
        said,
    })
}

/// The operation that `call` is about, in the common form.
fn operation(call: Call) -> Result<Operation, String> {
    let tool = call.tool;
    let field = |name: &str| text_of(&call.input, name, &OpenCode, &tool);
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
mod tests;
