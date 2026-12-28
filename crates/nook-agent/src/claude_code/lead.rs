//! What is different for Claude Code as the lead of a project, see section 1.13 of
//! `docs/agent-behavior.md`.

use std::collections::BTreeMap;

use serde_json::{Map, Value};

use super::sandbox::{list_in, object_in};

/// The tools that change files. A rule with only the name of a tool takes it from the agent.
const EDITS: [&str; 3] = ["Edit", "Write", "NotebookEdit"];

/// What the user can open in the sandbox of a task. [`turn_on`](super::sandbox::turn_on) refuses
/// it with an advice for the `[[agent]]`, which does not help a lead.
const OPENINGS: [(&str, &str); 3] = [
    ("filesystem", "allowWrite"),
    ("network", "allowedDomains"),
    ("network", "allowLocalBinding"),
];

/// Takes from a lead in `settings` what changes files or keeps notes of its own, and what the user
/// opens for tasks. Returns the variables that it gets for that.
pub(super) fn restrict(
    settings: &mut Map<String, Value>,
) -> Result<BTreeMap<String, String>, String> {
    let permissions = object_in(settings, "permissions", "permissions")?;
    list_in(permissions, "deny", "permissions")?.extend(EDITS.map(Value::from));
    // Such notes would be in no conversation that a person can see.
    settings.insert("autoMemoryEnabled".to_owned(), false.into());
    if let Some(sandbox) = settings.get_mut("sandbox").and_then(Value::as_object_mut) {
        sandbox.remove("excludedCommands");
        for (part, key) in OPENINGS {
            let part = sandbox.get_mut(part).and_then(Value::as_object_mut);
            part.and_then(|part| part.remove(key));
        }
    }
    let off = ("CLAUDE_CODE_DISABLE_AUTO_MEMORY", "1");
    Ok([(off.0.to_owned(), off.1.to_owned())].into())
}

#[cfg(test)]
mod tests;
