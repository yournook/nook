//! What is different for Claude Code as the lead of a project, see section 1.13 of
//! `docs/agent-behavior.md`.

use std::collections::BTreeMap;

use serde_json::{Map, Value};

use super::sandbox::{list_in, object_in};

/// The tools that change files. A rule with only the name of a tool takes it from the agent.
const EDITS: [&str; 3] = ["Edit", "Write", "NotebookEdit"];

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

/// Takes from a lead in `settings` what changes files or keeps notes of its own, and what the user
/// opens for tasks. Its commands write nowhere, whatever opens a directory for them. Returns the
/// variables that it gets for that.
pub(super) fn restrict(
    settings: &mut Map<String, Value>,
) -> Result<BTreeMap<String, String>, String> {
    let permissions = object_in(settings, "permissions", "permissions")?;
    list_in(permissions, "deny", "permissions")?.extend(EDITS.map(Value::from));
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
    let off = ("CLAUDE_CODE_DISABLE_AUTO_MEMORY", "1");
    Ok([(off.0.to_owned(), off.1.to_owned())].into())
}

#[cfg(test)]
mod tests;
