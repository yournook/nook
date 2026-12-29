//! What is different for Claude Code as the lead of a project, see section 1.13 of
//! `docs/agent-behavior.md`.

use std::collections::BTreeMap;
use std::path::Path;

use serde_json::{Map, Value, json};

use super::sandbox::{list_in, object_in};
use crate::Conversation;
use crate::operation::{ADD_TASK, LEAD_TOOLS, MCP};

/// The tools that change files. A rule with only the name of a tool takes it from the agent.
const EDITS: [&str; 3] = ["Edit", "Write", "NotebookEdit"];

/// The tools that let a later turn begin without a message of the person. Such a turn could look to
/// Nook as if the person had begun it, and then the lead may make tasks.
const LATER: [&str; 3] = ["CronCreate", "ScheduleWakeup", "Monitor"];

/// Variables that turn off the same, and what goes on in the background and reports when it is done.
const NOTHING_LATER: [&str; 2] = [
    "CLAUDE_CODE_DISABLE_CRON",
    "CLAUDE_CODE_DISABLE_BACKGROUND_TASKS",
];

/// What the user can open in the sandbox of a task. [`turn_on`](super::sandbox::turn_on) refuses
/// some of it with an advice for the `[[agent]]`, which does not help a lead. A database behind a
/// socket is no less than one behind a port, so `sandbox_localhost` opens both.
const OPENINGS: [(&str, &str); 5] = [
    ("filesystem", "allowWrite"),
    ("network", "allowedDomains"),
    ("network", "allowLocalBinding"),
    ("network", "allowUnixSockets"),
    ("network", "allowAllUnixSockets"),
];

/// Other ways out of the sandbox. They are turned off and not only left out, because the settings
/// that Nook gives count for more than the files of the user.
const WAYS_OUT: [&str; 2] = ["allowAppleEvents", "allowNestedUserNamespaces"];

/// Takes from a lead in `settings` what changes files, keeps notes of its own, or goes on without the
/// person, and what the user opens for tasks. Its commands write nowhere, whatever opens a directory for them. Returns the
/// variables that it gets for that.
pub(super) fn restrict(
    settings: &mut Map<String, Value>,
) -> Result<BTreeMap<String, String>, String> {
    let permissions = object_in(settings, "permissions", "permissions")?;
    let denied = EDITS.into_iter().chain(LATER).map(Value::from);
    list_in(permissions, "deny", "permissions")?.extend(denied);
    // The `env` in the settings of the repository counts for more than the environment.
    let variables = object_in(settings, "env", "env")?;
    variables.extend(NOTHING_LATER.map(|name| (name.to_owned(), "1".into())));
    // Such notes would be in no conversation that a person can see.
    settings.insert("autoMemoryEnabled".to_owned(), false.into());
    let sandbox = object_in(settings, "sandbox", "sandbox")?;
    sandbox.remove("excludedCommands");
    for (part, key) in OPENINGS {
        let part = sandbox.get_mut(part).and_then(Value::as_object_mut);
        part.and_then(|part| part.remove(key));
    }
    sandbox.extend(WAYS_OUT.map(|key| (key.to_owned(), false.into())));
    let filesystem = object_in(sandbox, "filesystem", "sandbox.filesystem")?;
    filesystem.insert("disabled".to_owned(), false.into());
    // An allowed directory of the user does not count against that, nor does one from `--add-dir`.
    list_in(filesystem, "denyWrite", "sandbox.filesystem")?.push("/".into());
    let off = ["CLAUDE_CODE_DISABLE_AUTO_MEMORY"]
        .into_iter()
        .chain(NOTHING_LATER);
    Ok(off.map(|name| (name.to_owned(), "1".to_owned())).collect())
}

/// Allows a lead in `settings` the one tool of `nook` that makes a task, and returns the
/// `--mcp-config` with the server of it.
///
/// The server has the random ID of the `conversation` in its name. So no settings of a person or a
/// repository can have given a server of their own the name that is allowed here.
pub(super) fn add_task_tool(
    settings: &mut Map<String, Value>,
    nook: &Path,
    conversation: Conversation<'_>,
) -> Result<String, String> {
    let (Conversation::New(id) | Conversation::Resumed(id)) = conversation;
    let server = format!("nook_{}", id.replace('-', ""));
    let permissions = object_in(settings, "permissions", "permissions")?;
    let rule = format!("{MCP}{server}__{ADD_TASK}");
    list_in(permissions, "allow", "permissions")?.push(rule.into());
    let nook = nook.to_str().ok_or("the path of nook is not UTF-8")?;
    // It gets the environment of Claude Code, and with it what proves that this lead asks. That is
    // in no file, because the files of a conversation are kept.
    let command = json!({ "type": "stdio", "command": nook, "args": [LEAD_TOOLS] });
    Ok(json!({ "mcpServers": { server: command } }).to_string())
}

#[cfg(test)]
mod tests;
