//! How Codex asks Nook before each operation, and how it says that it has started, see
//! sections 2.1 to 2.4 of `docs/agent-behavior.md`.
//!
//! Codex skips a hook that the user does not trust, and says nothing about it. Nook could pass
//! that trust itself, but the question is for the user. So it only says how to answer it.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde_json::Value;
use sha2::{Digest as _, Sha256};

use super::{Codex, args};
use crate::operation::{hook_command, path_in, tell_by_code, text_of, unknown};
use crate::{Hook, Message, Operation, Said, StartContext};

pub(super) const HOOK: Hook = Hook {
    read,
    tell: tell_by_code,
    is_often_silent: true,
    // It has a hook at the end of a turn, but what an answer to that does was never tried.
};

/// How many seconds Codex waits for `nook hook`, which gives up earlier by itself. Codex starts
/// it through the login shell of the user, which can take a part of that.
const TIMEOUT: u64 = 10;

/// The file with the lines that make Codex trust the hooks.
const TRUST_FILE: &str = "trust.toml";

/// What Codex takes for the file of the hooks that are in its arguments.
const SOURCE: &str = "/<session-flags>/config.toml";

/// The hook of Nook for one event.
struct EventHook {
    name: &'static str,
    /// What the trust calls the event.
    key: &'static str,
    command: String,
    timeout: u64,
    /// Whether the operation must not happen if the hook fails or takes too long.
    blocks: bool,
}

/// The hooks of an agent. Codex also has an event after an operation, but nobody has seen that it says
/// how the operation ended.
fn hooks(context: &StartContext<'_>) -> Result<Vec<EventHook>, String> {
    let command = hook_command(context.nook, &Codex)?;
    let usual = |name, key| EventHook {
        name,
        key,
        command: command.clone(),
        timeout: TIMEOUT,
        blocks: false,
    };
    Ok(vec![
        EventHook {
            blocks: true,
            ..usual("PreToolUse", "pre_tool_use")
        },
        usual("SessionStart", "session_start"),
    ])
}

/// `text` as a string in TOML, which reads every escape sequence that JSON has.
pub(super) fn quoted(text: &str) -> String {
    Value::from(text).to_string()
}

/// The arguments that give Codex the hooks. It adds them to those in the configuration of the
/// user.
pub(super) fn args(context: &StartContext<'_>) -> Result<Vec<String>, String> {
    let keys = args::overridden(context.args)?;
    let is_hook = |key: &&String| {
        let mut parts = key.split('.');
        parts.next() == Some("hooks") && parts.next() != Some("state")
    };
    if let Some(key) = keys.iter().find(is_hook) {
        return Err(format!(
            "`{key}` in its args would replace the hooks of Nook: put your hooks into {} instead",
            args::home(context.environment)
                .join("config.toml")
                .display()
        ));
    }
    let hooks = hooks(context)?.into_iter().flat_map(|event| {
        let (command, timeout) = (quoted(&event.command), event.timeout);
        let mut hook = format!(r#"type="command",command={command},timeout={timeout}"#);
        if event.blocks {
            hook += r#",onFailure="block""#;
        }
        args::config(
            &format!("hooks.{}", event.name),
            &format!("[{{hooks=[{{{hook}}}]}}]"),
        )
    });
    Ok(hooks.collect())
}

/// The file with the lines that make Codex trust the hooks, and a sentence for the user about
/// it. `home` is the directory with their configuration.
pub(super) fn trust(
    context: &StartContext<'_>,
    home: &Path,
) -> Result<((String, String), String), String> {
    let command = hook_command(context.nook, &Codex)?;
    let config = home.join("config.toml");
    let config = config.display();
    let mut lines = format!(
        "# Codex runs the hooks of Nook only if you trust them. They run\n\
         #   {command}\n\
         # when Codex starts and before each operation. To trust them, add all of these lines\n\
         # to the end of {config}, in place of older ones with the same names.\n"
    );
    lines.extend(hooks(context)?.iter().map(|event| {
        let (key, hash) = (trust_key(event), trusted_hash(event));
        format!("\n[hooks.state.\"{key}\"]\ntrusted_hash = \"{hash}\"\n")
    }));
    let advice = format!(
        "Codex runs the hooks of Nook only if you trust them: add the lines of {} to {config}",
        context.files.join(TRUST_FILE).display()
    );
    Ok(((TRUST_FILE.to_owned(), lines), advice))
}

fn trust_key(event: &EventHook) -> String {
    format!("{SOURCE}:{}:0:0", event.key)
}

/// The hash by which Codex knows a hook again: that of its JSON with sorted keys, no spaces,
/// and only the optional fields that are set.
fn trusted_hash(event: &EventHook) -> String {
    let mut hook = BTreeMap::from([
        ("async", Value::from(false)),
        ("command", event.command.as_str().into()),
        ("timeout", event.timeout.into()),
        ("type", "command".into()),
    ]);
    if event.blocks {
        hook.insert("onFailure", "block".into());
    }
    let hook = serde_json::to_string(&hook).expect("a map with texts as keys is JSON");
    let form = format!(r#"{{"event_name":"{}","hooks":[{hook}]}}"#, event.key);
    format!("sha256:{:x}", Sha256::digest(form))
}

/// What Codex sends to a hook, as far as Nook needs it.
#[derive(Debug, Deserialize)]
struct Input {
    session_id: Option<String>,
    transcript_path: Option<PathBuf>,
    /// Only an agent that Codex started has one.
    agent_id: Option<Value>,
    #[serde(flatten)]
    event: HookEvent,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "hook_event_name")]
enum HookEvent {
    SessionStart,
    PreToolUse(Call),
}

#[derive(Debug, Deserialize)]
struct Call {
    cwd: String,
    /// It comes with a patch that a command applies.
    workspace_cwd: Option<String>,
    tool_name: String,
    tool_input: Value,
    tool_use_id: Option<String>,
}

fn read(input: &[u8]) -> Result<Message, String> {
    let input: Input = serde_json::from_slice(input)
        .map_err(|error| format!("what Codex sent has an unknown form: {error}"))?;
    // Nobody has seen which conversation such an agent names, and it is not the one of the task.
    let is_main = input.agent_id.is_none();
    let said = match input.event {
        HookEvent::SessionStart => Said::Started,
        HookEvent::PreToolUse(call) => Said::Asks {
            call: call.tool_use_id.clone(),
            operation: operation(call)?,
        },
    };
    Ok(Message {
        session: input.session_id.filter(|_| is_main),
        transcript: input.transcript_path.filter(|_| is_main),
        said,
    })
}

/// The operation that `call` is about, in the common form. Codex reads files and the web with
/// commands.
fn operation(call: Call) -> Result<Operation, String> {
    let tool = call.tool_name;
    let command = || text_of(&call.tool_input, "command", &Codex, &tool);
    Ok(match tool.as_str() {
        "Bash" => Operation::Command {
            command: command()?,
        },
        "apply_patch" => {
            // It is not known which of the two a path in the patch starts from.
            let dirs = [Some(&call.cwd), call.workspace_cwd.as_ref()];
            Operation::Edit {
                paths: paths_in(&command()?, &dirs.into_iter().flatten().collect::<Vec<_>>())?,
            }
        }
        // What Codex says about it is not known, so this names only the tool.
        "spawn_agent" => Operation::Subagent { description: tool },
        _ => unknown(tool, call.tool_input),
    })
}

/// What stands in front of a path in a patch.
const PATHS: [&str; 4] = [
    "*** Add File:",
    "*** Update File:",
    "*** Delete File:",
    "*** Move to:",
];

/// The lines with stars in a patch that name no file.
const MARKS: [&str; 3] = ["*** Begin Patch", "*** End Patch", "*** End of File"];

/// The files that `patch` changes, seen from each of `dirs`. A line that could name one in a way
/// that Nook does not know is an error, so that no change gets by.
fn paths_in(patch: &str, dirs: &[&String]) -> Result<Vec<String>, String> {
    let mut paths = Vec::new();
    for line in patch.lines() {
        // With spaces in front, it can also be a line of a file, which then counts too.
        let text = line.trim();
        if let Some(path) = PATHS.iter().find_map(|start| text.strip_prefix(start)) {
            for dir in dirs {
                let seen = path_in(dir, path.trim());
                if !paths.contains(&seen) {
                    paths.push(seen);
                }
            }
        } else if line.starts_with("***") && !MARKS.contains(&text) {
            return Err(format!(
                "Codex sent a patch with a line that Nook does not know: {text}"
            ));
        }
    }
    if paths.is_empty() {
        return Err("Codex sent a patch that names no file".to_owned());
    }
    Ok(paths)
}

#[cfg(test)]
mod tests;
