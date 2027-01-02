//! The switch in `~/.nook/nook.toml` that lets Nook merge by itself. The nook.toml of a project has
//! to ask for it too, and nothing here writes that one.

use nook_protocol::paths::NookDir;
use nook_words::say;
use toml::Table;

use super::edit;
use super::file::{LOCK_WAIT, in_place, text_of};
use crate::tell::mistake_in_settings;
use crate::text::one_line;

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

/// An error says what is wrong with the file. Only the daemon knows everything that can be in it,
/// and it merges nothing while it finds a mistake.
pub fn look(nook: &NookDir) -> Result<bool, String> {
    let is_on = read(nook)?;
    match mistake_in_settings(nook) {
        Some(mistake) => Err(one_line(&mistake)),
        None => Ok(is_on),
    }
}

fn read(nook: &NookDir) -> Result<bool, String> {
    let Some(text) = text_of(&nook.config_file(), FILE)? else {
        return Ok(false);
    };
    let root: Table = text.parse().map_err(|_| wrong())?;
    match root.get(TABLE).and_then(|table| table.get(KEY)) {
        None => Ok(false),
        Some(value) => value.as_bool().ok_or_else(wrong),
    }
}

/// Leaves every other byte of the file as it is, and returns what it says then. A file with a
/// mistake stays as it is.
pub fn turn(nook: &NookDir, on: bool) -> Result<bool, String> {
    look(nook)?;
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
