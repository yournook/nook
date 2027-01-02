//! What `plugin.js` sends to `nook hook opencode`, see section 4.2 of `docs/agent-behavior.md`.
//!
//! The plugin uses the hook after an operation only to give the agent what Nook told it before, so
//! it does not say how an operation ended.

use serde::Deserialize;
use serde_json::Value;

use super::OpenCode;
use crate::operation::{path_in, tell_by_code, text_of};
use crate::{Hook, MCP, Message, Operation, Said, Told};

pub(super) const HOOK: Hook = Hook {
    read,
    tell: tell_by_code,
    // The plugin does the rest.
    inform: |_, news| Told {
        stdout: news.to_owned(),
        ..Told::default()
    },
    is_often_silent: true,
    tells_ends: false,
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
    Before {
        /// Whether it is the agent of the task, and not one of its subagents.
        #[serde(default)]
        is_main: bool,
        #[serde(flatten)]
        call: Call,
    },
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
    let (can_be_told, said) = match input.event {
        Event::Started => (false, Said::Started),
        Event::Before { is_main, call } => {
            let asks = Said::Asks {
                call: call.id.clone(),
                operation: operation(call)?,
            };
            (is_main, asks)
        }
    };
    Ok(Message {
        session: input.session,
        transcript: None,
        can_be_told,
        said,
    })
}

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
        // Nook does not read the files out of their input, and one could be a file of Nook.
        "patch" | "apply_patch" => {
            return Err(format!(
                "nook cannot tell which files a {tool} of OpenCode changes, so use `edit` or \
                 `write`"
            ));
        }
        // They only search.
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
