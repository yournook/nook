//! The switch in `~/.nook/nook.toml` that lets Nook merge by itself. The nook.toml of a project has
//! to ask for it too, and nothing here writes that one.

use nook_protocol::paths::NookDir;
use nook_words::say;
use toml::Table;

use super::edit;
use super::file::{LOCK_WAIT, in_place, text_of};

const FILE: &str = "~/.nook/nook.toml";
const TABLE: &str = "pull_request";
const KEY: &str = "auto_merge";

#[must_use]
pub fn name() -> &'static str {
    say!("Merge by itself")
}

#[must_use]
pub fn about() -> &'static str {
    say!(
        "On this machine, nook merges what passed everything, if the nook.toml of the project asks for it too: `auto_merge = true` below `[pull_request]`."
    )
}

/// An error says what is wrong with the file.
pub fn look(nook: &NookDir) -> Result<bool, String> {
    let Some(text) = text_of(&nook.config_file(), FILE)? else {
        return Ok(false);
    };
    let root: Table = text.parse().map_err(|_| wrong())?;
    match root.get(TABLE).and_then(|table| table.get(KEY)) {
        None => Ok(false),
        Some(value) => value.as_bool().ok_or_else(wrong),
    }
}

/// Leaves every other byte of the file as it is, and returns what it says then.
pub fn turn(nook: &NookDir, on: bool) -> Result<bool, String> {
    let value = if on { "true" } else { "false" };
    in_place(nook, &nook.config_file(), FILE, LOCK_WAIT, |text| {
        edit::with(text, &[TABLE, KEY], Some(value)).ok_or_else(wrong)
    })?;
    look(nook)
}

fn wrong() -> String {
    say!(
        "{file} has a mistake. Correct it with an editor first",
        file = FILE
    )
}

#[cfg(test)]
mod tests;
