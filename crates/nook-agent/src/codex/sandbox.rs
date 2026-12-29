//! The arguments that turn on the sandbox of Codex, see section 2.8 of `docs/agent-behavior.md`.
//!
//! Hooks run outside of it, so `nook hook` reaches the daemon without an opening.
//!
//! Codex has two ways to choose a sandbox: a mode, and a profile, which can open hosts one by
//! one. Nobody has tried what it does with both, so whatever else chooses one is an error.

use std::ffi::OsStr;
use std::path::Path;

use super::args::{self, SANDBOX, config, overridden};
use super::hook::quoted;
use crate::options::take;
use crate::sandbox::{Sandbox, check_programs, real};
use crate::{Reader, StartContext};

/// The program that the sandbox needs on Linux, and its package. Without it, Codex uses one of
/// its own, which may not start, and nobody knows what then happens to a command.
const PROGRAMS: [(&str, &str); 1] = [("bwrap", "bubblewrap")];

const WRITES: &str = "workspace-write";
pub(super) const READS: &str = "read-only";

/// The mode without a sandbox.
const NONE: &str = "danger-full-access";

/// The feature that limits the hosts. Without it, a profile with a network opens all of them.
pub(super) const PROXY: &str = "network_proxy";

/// The key with the directories that commands may write to, only for [`WRITES`].
const ROOTS: &str = "sandbox_workspace_write.writable_roots";

/// The option that opens one more such directory.
pub(super) const ADD_DIR: &str = "--add-dir";

/// The keys that decide about the sandbox, each with everything below it.
const DECIDING: [&str; 6] = [
    "approval_policy",
    "default_permissions",
    "features.network_proxy",
    "permissions",
    "sandbox_mode",
    "sandbox_workspace_write.network_access",
];

/// Takes the mode out of the arguments `user`, and returns those for `sandbox`. The mode says
/// what the agent may write, so Nook does not choose it.
pub(super) fn turn_on(
    user: &mut Vec<String>,
    sandbox: &Sandbox,
    context: &StartContext<'_>,
) -> Result<Vec<String>, String> {
    check_programs(
        std::env::consts::OS,
        context.environment,
        &PROGRAMS,
        context.is_lead,
    )?;
    check_args(user)?;
    let mode = take(user, &SANDBOX)?.pop().ok_or_else(|| {
        format!(
            "its sandbox needs to know whether it may write: add \"--sandbox\", \"{WRITES}\" to its \
             args and its interactive_args"
        )
    })?;
    if ![WRITES, READS].contains(&mode.as_str()) {
        return Err(format!(
            "`--sandbox {mode}` in its args is no sandbox that Nook knows: use {WRITES} or {READS}, \
             or set sandbox = false in its [[agent]]"
        ));
    }
    if sandbox.localhost {
        return Err(
            "`sandbox_localhost` of its [[agent]] is true, and nobody has tried how Codex opens \
             only this machine: take it out, or set sandbox = false"
                .to_owned(),
        );
    }
    let writable = sandbox.writable(context.environment)?;
    if !writable.is_empty() && (mode != WRITES || !sandbox.hosts.is_empty()) {
        return Err(format!(
            "`sandbox_write` of its [[agent]] needs `--sandbox {WRITES}` in its args and no \
             `sandbox_hosts`: nobody has tried what Codex makes of anything else"
        ));
    }
    let mut added = if sandbox.hosts.is_empty() {
        check_files(context, "default_permissions")?;
        let mut added = vec!["--sandbox".to_owned(), mode];
        added.extend(config("sandbox_workspace_write.network_access", "false"));
        if !writable.is_empty() {
            let dirs: Vec<_> = writable.iter().map(|dir| quoted(dir)).collect();
            added.extend(config(ROOTS, &format!("[{}]", dirs.join(","))));
        }
        added
    } else {
        check_files(context, "sandbox_mode")?;
        with_hosts(&mode, &sandbox.hosts)?
    };
    // Otherwise Codex can ask whether a command may run outside of the sandbox.
    added.extend(config("approval_policy", "\"never\""));
    Ok(added)
}

/// The arguments for a sandbox that reaches `hosts`.
fn with_hosts(mode: &str, hosts: &[String]) -> Result<Vec<String>, String> {
    if mode != WRITES {
        return Err(format!(
            "`sandbox_hosts` of its [[agent]] needs `--sandbox {WRITES}` in its args"
        ));
    }
    if let Some(host) = hosts.iter().find(|host| host.contains('*')) {
        return Err(format!(
            "`sandbox_hosts` of its [[agent]] has {host:?}, and nobody has tried what Codex makes \
             of a `*`: name each host"
        ));
    }
    let domains = hosts
        .iter()
        .map(|host| format!("{}=\"allow\"", quoted(host)));
    let domains = format!("{{{}}}", domains.collect::<Vec<_>>().join(","));
    let mut added = vec!["--enable".to_owned(), PROXY.to_owned()];
    for (key, value) in [
        ("default_permissions", "\"nook\""),
        ("permissions.nook.extends", "\":workspace\""),
        ("permissions.nook.network.enabled", "true"),
        ("permissions.nook.network.domains", &domains),
    ] {
        added.extend(config(key, value));
    }
    Ok(added)
}

/// Fails if the sandbox of `reader` lets commands write in `dir`, which the agent is only to read.
/// Without a sandbox they can write everywhere, so no directory is worse than another one then.
///
/// The settings of the user can choose the mode too. So if the arguments do not, it counts as the
/// one that writes.
pub(super) fn check_read(dir: &str, reader: &Reader<'_>) -> Result<(), String> {
    let mode = take(&mut reader.args.to_vec(), &SANDBOX)?.pop();
    let is_known = mode.is_some_and(|mode| [READS, NONE].contains(&mode.as_str()));
    if is_known || options(reader.args).any(|arg| turns_off(arg)) {
        return Ok(());
    }
    let variable = reader.environment.get(OsStr::new("TMPDIR"));
    let variable = variable.filter(|dir| !dir.is_empty()).map(Path::new);
    let named = { reader.sandbox }.map_or(Ok(Vec::new()), |it| it.writable(reader.environment))?;
    // The user is told of the first one, so those that a setting can change come first.
    let open = { named.iter().map(Path::new) }.chain(reader.temporary.or(variable));
    let mut open = open.chain([Path::new("/tmp")]).map(real);
    let dir = Path::new(dir);
    match open.find(|open| dir.starts_with(open) || open.starts_with(dir)) {
        None => Ok(()),
        Some(open) => Err(format!(
            "the sandbox of Codex lets commands write in {}, so nothing would keep them from \
             changing files in {}",
            open.display(),
            dir.display()
        )),
    }
}

/// What of the arguments `args` can be an option.
fn options(args: &[String]) -> impl Iterator<Item = &String> + Clone {
    args.iter().take_while(|&arg| arg != "--")
}

/// Whether the option `arg` turns the sandbox off.
fn turns_off(arg: &str) -> bool {
    arg.starts_with("--dangerously-bypass-approvals") || arg == "--yolo"
}

/// Fails if something in the arguments `user` could open the sandbox.
fn check_args(user: &[String]) -> Result<(), String> {
    let options = options(user);
    let opens = |arg: &&String| turns_off(arg) || arg.contains(PROXY);
    let keys = overridden(user)?;
    let is_add_dir = |arg: &String| arg.split('=').next() == Some(ADD_DIR);
    let adds_dir = options.clone().any(is_add_dir).then_some(ADD_DIR);
    let names_roots = keys.iter().any(|key| key == ROOTS).then_some(ROOTS);
    if let Some(found) = adds_dir.or(names_roots) {
        return Err(format!(
            "`{found}` is in its args: name these directories in `sandbox_write` of its [[agent]] \
             instead"
        ));
    }
    // The table around a deciding key counts as well.
    let decides = |key: &&String| {
        DECIDING.iter().any(|&deciding| {
            let is_in = |inner: &str, outer: &str| {
                { inner.strip_prefix(outer) }
                    .is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
            };
            is_in(key, deciding) || is_in(deciding, key)
        })
    };
    let found = options.clone().find(opens);
    match found.or_else(|| keys.iter().find(decides)) {
        None => Ok(()),
        Some(found) => Err(format!(
            "`{found}` in its args decides about its sandbox: take it out, or set sandbox = false \
             in its [[agent]]"
        )),
    }
}

/// Fails if a configuration of Codex has `key`, which chooses a sandbox in the other way. For a lead,
/// each profile in it counts too, whichever one the user has chosen.
fn check_files(context: &StartContext<'_>, key: &str) -> Result<(), String> {
    let home =
        args::absolute_home(context).ok_or("there is no HOME, so its settings cannot be found")?;
    for dir in [home, context.worktree.join(".codex")] {
        let path = dir.join("config.toml");
        let shown = path.display();
        let Some(settings) = args::read_settings(&path)? else {
            continue;
        };
        let profiles = settings.get("profiles").and_then(toml::Value::as_table);
        let mut profiles = profiles.into_iter().flat_map(toml::Table::values);
        let in_profile = context.is_lead && profiles.any(|it| it.get(key).is_some());
        if settings.contains_key(key) || in_profile {
            let without = if context.is_lead {
                ""
            } else {
                ", or set sandbox = false in its [[agent]]"
            };
            return Err(format!(
                "`{key}` in {shown} chooses a sandbox in another way than Nook does here, and \
                 nobody has tried which one counts: take it out{without}"
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
