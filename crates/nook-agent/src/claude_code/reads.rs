//! How Claude Code gets other repositories to read and is kept from changing them, see section
//! 1.12 of `docs/agent-behavior.md`.
//!
//! Rules in its settings allow it to read them, and deny it to edit them. With `--restricted`,
//! its tools for files see only its own directories whatever the rules say, so `--add-dir` makes
//! each repository one of them. That also lets the agent edit there, which the rules that deny it
//! take away again. Without `--restricted`, the option is not used, because Claude Code would
//! take skills from there.

use serde_json::{Map, Value};

use super::sandbox::{self, list_in, object_in};
use crate::{Reader, StartContext};

/// Keeps the file tools in the directories of the agent, and ignores the settings of a project.
pub(super) const RESTRICTED: &str = "--restricted";

/// Has all directories behind it until the next option.
const ADD_DIR: &str = "--add-dir";

/// What means something else than itself in the path of a rule, or could end it.
const SPECIAL: [char; 9] = ['*', '?', '[', ']', '{', '}', '(', ')', '\\'];

/// Fails if no rule can name `dir`, because the rule would be about other files too, or about
/// none.
pub(super) fn check(dir: &str, _: &Reader<'_>) -> Result<(), String> {
    match dir
        .chars()
        .find(|char| SPECIAL.contains(char) || char.is_control())
    {
        None => Ok(()),
        Some(char) => Err(format!(
            "{dir} has the character {char:?}, which the rules of Claude Code cannot name"
        )),
    }
}

/// Lets the agent read what is in [`StartContext::reads`], which it otherwise asks for, and denies
/// it to edit that, whatever else allows it. If the sandbox is on, commands cannot write there
/// either.
pub(super) fn open(
    settings: &mut Map<String, Value>,
    context: &StartContext<'_>,
) -> Result<(), String> {
    if context.reads.is_empty() {
        return Ok(());
    }
    let permissions = object_in(settings, "permissions", "permissions")?;
    for (key, tool) in [("allow", "Read"), ("deny", "Edit")] {
        // With one `/`, a path starts at the directory of the settings.
        let rules = { context.reads.iter() }.map(|dir| format!("{tool}(/{dir}/**)").into());
        list_in(permissions, key, "permissions")?.extend(rules);
    }
    // By the `[[agent]]`, or by the user in the settings themselves.
    let is_sandboxed = { settings.get("sandbox") }
        .and_then(|sandbox| sandbox.get("enabled"))
        .is_some_and(|enabled| *enabled == true);
    if is_sandboxed {
        sandbox::close(settings, context.reads)?;
    }
    Ok(())
}

/// The arguments that make `reads` directories of an agent with the arguments `user`, if it sees
/// no others. An option has to follow them.
pub(super) fn arguments(user: &[String], reads: &[&str]) -> Vec<String> {
    let mut options = user.iter().take_while(|arg| *arg != "--");
    if reads.is_empty() || !options.any(|arg| arg == RESTRICTED) {
        return Vec::new();
    }
    let dirs = reads.iter().copied();
    [ADD_DIR]
        .into_iter()
        .chain(dirs)
        .map(str::to_owned)
        .collect()
}

#[cfg(test)]
mod tests;
