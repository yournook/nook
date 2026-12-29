//! What is different for Claude Code as the lead of a project, see section 1.13 of
//! `docs/agent-behavior.md`.

use std::collections::BTreeMap;
use std::path::Path;

use serde_json::{Map, Value, json};

use super::reads::RESTRICTED;
use super::sandbox::{list_in, object_in};
use crate::operation::{ADD_TASK, DRAFT_PLAN, LEAD_TOOLS, MCP};
use crate::{AsLead, Conversation, Sandbox};

/// What the arguments open, [`tools`] and [`restrict`] close at the start.
pub(super) const LEAD: AsLead = AsLead {
    settle: |args, sandbox| {
        // What a person opens for tasks is not for a lead, which writes nowhere.
        let sandbox = Sandbox {
            write: Vec::new(),
            ..sandbox.clone()
        };
        Ok((args.to_vec(), sandbox))
    },
    check_version: None,
};

/// The built-in tools that a lead has: to read, to search, to ask the person, to use subagents, and to
/// find the tools of MCP servers, which are not built in and stay. It has no other one, because each
/// version of Claude Code can bring tools that change something elsewhere or begin a turn later.
/// `Agent` is `Task` in the list of some versions.
const TOOLS: [&str; 10] = [
    "Agent",
    "AskUserQuestion",
    "Bash",
    "Glob",
    "Grep",
    "Read",
    "Task",
    "ToolSearch",
    "WebFetch",
    "WebSearch",
];

/// The option that names the built-in tools. It takes all words up to the next option.
const TOOLS_OPTION: &str = "--tools";

/// Those of [`TOOLS`] that an agent with [`RESTRICTED`] has only if [`TOOLS_OPTION`] names them.
const NOT_RESTRICTED: [&str; 2] = ["Bash", "WebFetch"];

/// The tools that change files. [`TOOLS`] has none of them, but a rule that denies them also refuses a
/// command that writes.
const EDITS: [&str; 3] = ["Edit", "Write", "NotebookEdit"];

/// Variables that turn off scheduled prompts, and what goes on in the background and reports when it
/// is done. A turn that begins so could look to Nook as if the person had begun it, and then the lead
/// may make tasks.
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

/// The arguments that give a lead only [`TOOLS`]. An option has to follow them. If the arguments of the
/// `user` name tools too, they are taken out, and the lead has only those that are in both lists. With
/// their [`RESTRICTED`], it has [`NOT_RESTRICTED`] only if they name it.
pub(super) fn tools(user: &mut Vec<String>) -> [String; 2] {
    let own = take_tools(user);
    let names = own.iter().flatten();
    let names: Vec<_> = names.flat_map(|names| names.split([',', ' '])).collect();
    let has_defaults = own.is_none() || names.contains(&"default");
    let mut options = user.iter().take_while(|arg| *arg != "--");
    let is_restricted = options.any(|arg| arg == RESTRICTED);
    let is_open = |tool: &&str| {
        let is_default = !is_restricted || !NOT_RESTRICTED.contains(tool);
        names.contains(tool) || (has_defaults && is_default)
    };
    let tools: Vec<_> = TOOLS.into_iter().filter(is_open).collect();
    [TOOLS_OPTION.to_owned(), tools.join(",")]
}

/// Takes [`TOOLS_OPTION`] out of `args` with all words that belong to it, and returns those, if the
/// option was there. Words that belong to no option because they followed `--tools=<names>` go to the
/// front, where they belong to none either.
fn take_tools(args: &mut Vec<String>) -> Option<Vec<String>> {
    let (mut taken, mut free, mut others) = (None, Vec::new(), Vec::new());
    let (mut is_value, mut is_free) = (false, false);
    let mut rest = std::mem::take(args).into_iter();
    while let Some(arg) = rest.next() {
        let value = { arg.strip_prefix(TOOLS_OPTION) }.and_then(|rest| rest.strip_prefix('='));
        if let Some(value) = value {
            taken.get_or_insert_with(Vec::new).push(value.to_owned());
            (is_value, is_free) = (false, true);
        } else if arg == TOOLS_OPTION {
            taken.get_or_insert_with(Vec::new);
            is_value = true;
        } else if is_value && !arg.starts_with('-') {
            taken.get_or_insert_with(Vec::new).push(arg);
        } else if is_free && !arg.starts_with('-') {
            free.push(arg);
        } else {
            (is_value, is_free) = (false, false);
            let is_end = arg == "--";
            others.push(arg);
            if is_end {
                others.extend(rest.by_ref());
            }
        }
    }
    free.append(&mut others);
    *args = free;
    taken
}

/// Takes from a lead in `settings` what changes files, keeps notes of its own, or goes on without the
/// person, and what the user opens for tasks. Its commands write nowhere, whatever opens a directory
/// for them. Returns the variables that it gets for that.
pub(super) fn restrict(
    settings: &mut Map<String, Value>,
) -> Result<BTreeMap<String, String>, String> {
    let permissions = object_in(settings, "permissions", "permissions")?;
    list_in(permissions, "deny", "permissions")?.extend(EDITS.map(Value::from));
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

/// Allows a lead in `settings` the tools of `nook` that make a task and draft a plan, and returns the
/// `--mcp-config` with the server of them.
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
    let rules = [ADD_TASK, DRAFT_PLAN].map(|tool| format!("{MCP}{server}__{tool}").into());
    list_in(permissions, "allow", "permissions")?.extend(rules);
    let nook = nook.to_str().ok_or("the path of nook is not UTF-8")?;
    // It gets the environment of Claude Code, and with it what proves that this lead asks. That is
    // in no file, because the files of a conversation are kept.
    let command = json!({ "type": "stdio", "command": nook, "args": [LEAD_TOOLS] });
    Ok(json!({ "mcpServers": { server: command } }).to_string())
}

#[cfg(test)]
mod tests;
