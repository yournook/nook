//! The settings that turn on the sandbox of Claude Code, see section 1.9 of
//! `docs/agent-behavior.md`.
//!
//! Hooks run outside of it, so `nook hook` reaches the daemon without an opening.

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::path::Path;

use serde_json::{Map, Value, json};

use crate::Temporary;
use crate::sandbox::{Sandbox, real};

/// The programs that the sandbox needs on Linux, each with its package. Without one, Claude Code
/// would not start either, but does not say what to install.
pub(super) const PROGRAMS: [(&str, &str); 2] = [("bwrap", "bubblewrap"), ("socat", "socat")];

/// Where PostgreSQL and MySQL listen on macOS unless they are told otherwise. Many programs
/// connect there and not to a port. `/tmp` is a link to `/private/tmp` there, and one of the two
/// paths opens a socket for both.
const DATABASES: [&str; 2] = ["/tmp/.s.PGSQL.5432", "/tmp/mysql.sock"];

/// The variable with the file of Nook that keeps the Git of the agent from pushing.
const GIT_CONFIG: &str = "GIT_CONFIG_SYSTEM";

/// Turns the sandbox on in `settings`, which can have settings of the user for it. The agent has
/// the variables `environment`.
pub(super) fn turn_on(
    settings: &mut Map<String, Value>,
    sandbox: &Sandbox,
    environment: &BTreeMap<OsString, OsString>,
) -> Result<(), String> {
    let own = object_in(settings, "sandbox", "sandbox")?;
    if own.contains_key("excludedCommands") {
        return Err(
            "`sandbox.excludedCommands` in its settings lets commands run outside of the \
             sandbox: take it out, or set sandbox = false in its [[agent]]"
                .to_owned(),
        );
    }
    for (key, value) in [
        ("enabled", true),
        ("failIfUnavailable", true),
        // Otherwise the agent can run a command that failed again outside of the sandbox.
        ("allowUnsandboxedCommands", false),
    ] {
        own.insert(key.to_owned(), value.into());
    }
    // Otherwise commands in the sandbox may run although the user did not allow them.
    own.entry("autoAllowBashIfSandboxed")
        .or_insert_with(|| false.into());
    let writable = sandbox.writable(environment)?;
    let filesystem = object_in(own, "filesystem", "sandbox.filesystem")?;
    set(
        filesystem,
        "allowWrite",
        json!(writable),
        "`sandbox.filesystem.allowWrite` is in its settings: name these directories in \
         `sandbox_write` of its [[agent]] instead",
    )?;
    if let Some(first) = environment.get(OsStr::new(GIT_CONFIG)) {
        // Git ends with an error if it is there and cannot be read. The user can have closed a
        // directory around it with `denyRead`, also in settings that Nook does not see.
        add_path(filesystem, "allowRead", &real(Path::new(first)))?;
    }
    let network = object_in(own, "network", "sandbox.network")?;
    set(
        network,
        "allowedDomains",
        json!(sandbox.hosts),
        "`sandbox.network.allowedDomains` is in its settings: name these hosts in \
         `sandbox_hosts` of its [[agent]] instead",
    )?;
    set(
        network,
        "allowLocalBinding",
        json!(sandbox.localhost),
        "`sandbox.network.allowLocalBinding` is in its settings: set `sandbox_localhost` of its \
         [[agent]] instead",
    )?;
    if sandbox.localhost {
        let sockets = { network.entry("allowUnixSockets") }.or_insert_with(|| json!([]));
        let sockets = sockets
            .as_array_mut()
            .ok_or("`sandbox.network.allowUnixSockets` in its settings is not a list")?;
        sockets.extend(DATABASES.map(Value::from));
        // Tests talk over sockets of their own there, such as the parallel ones of Rails. A
        // directory opens all sockets below it.
        sockets.push(temporary(environment).into());
    }
    Ok(())
}

/// Lets commands also write to the directory `temporary` of the task, but not to its mark, in
/// `settings` in which the sandbox is on. Claude Code gives commands another `TMPDIR`, but its
/// own tools and the checks use this one, so a command can be told to change a file in it.
pub(super) fn open_temporary(
    settings: &mut Map<String, Value>,
    temporary: &Temporary<'_>,
) -> Result<(), String> {
    let own = object_in(settings, "sandbox", "sandbox")?;
    let filesystem = object_in(own, "filesystem", "sandbox.filesystem")?;
    // The system compares paths without links.
    let dir = real(temporary.dir);
    add_path(filesystem, "denyWrite", &dir.join(temporary.mark))?;
    add_path(filesystem, "allowWrite", &dir)
}

/// Adds `path` to the list `key` in `filesystem`, which can have paths of the user.
fn add_path(filesystem: &mut Map<String, Value>, key: &str, path: &Path) -> Result<(), String> {
    let text =
        { path.to_str() }.ok_or_else(|| format!("the path {} is not UTF-8", path.display()))?;
    list_in(filesystem, key, "sandbox.filesystem")?.push(text.into());
    Ok(())
}

/// Keeps commands from writing to `dirs`, in `settings` in which the sandbox is on. That counts
/// for more than an opening for a directory around one of them.
pub(super) fn close(settings: &mut Map<String, Value>, dirs: &[&str]) -> Result<(), String> {
    let own = object_in(settings, "sandbox", "sandbox")?;
    let filesystem = object_in(own, "filesystem", "sandbox.filesystem")?;
    let closed = list_in(filesystem, "denyWrite", "sandbox.filesystem")?;
    closed.extend(dirs.iter().map(|&dir| Value::from(dir)));
    Ok(())
}

/// The directory for temporary files that Claude Code gives to commands in the sandbox, for an
/// agent with the variables `environment`. All agents of the user share it.
fn temporary(environment: &BTreeMap<OsString, OsString>) -> String {
    let parent = environment.get(OsStr::new("CLAUDE_CODE_TMPDIR"));
    let parent = parent.and_then(|dir| dir.to_str());
    let parent = parent.filter(|dir| !dir.is_empty()).unwrap_or("/tmp");
    let user = rustix::process::getuid().as_raw();
    format!("{}/claude-{user}", parent.trim_end_matches('/'))
}

/// Adds `key` to `table`. Fails with `taken` if the user has it there, because the `[[agent]]`
/// has a key for it, which Nook checks and shows.
fn set(table: &mut Map<String, Value>, key: &str, value: Value, taken: &str) -> Result<(), String> {
    match table.insert(key.to_owned(), value) {
        None => Ok(()),
        Some(_) => Err(taken.to_owned()),
    }
}

/// The object `key` in `parent`, which is created if it is missing. `path` is its name for the
/// user.
pub(super) fn object_in<'a>(
    parent: &'a mut Map<String, Value>,
    key: &str,
    path: &str,
) -> Result<&'a mut Map<String, Value>, String> {
    parent
        .entry(key)
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or_else(|| format!("`{path}` in its settings is not an object"))
}

/// The list `key` in `parent`, which is created if it is missing. `path` is the name of `parent`
/// for the user.
pub(super) fn list_in<'a>(
    parent: &'a mut Map<String, Value>,
    key: &str,
    path: &str,
) -> Result<&'a mut Vec<Value>, String> {
    parent
        .entry(key)
        .or_insert_with(|| json!([]))
        .as_array_mut()
        .ok_or_else(|| format!("`{path}.{key}` in its settings is not a list"))
}

#[cfg(test)]
mod tests;
