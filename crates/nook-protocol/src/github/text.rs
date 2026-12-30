//! Text of GitHub that others chose, made one line where the answer is read.
//!
//! Nook puts it into what an agent reads as if it had written it, so a line break in it would
//! begin a paragraph that looks like an instruction of Nook. Who reads it later does not clean
//! it again. A comment and an issue are texts of their own and keep their lines.
//!
//! An older version stored some of it with its line breaks, so what is read back from the
//! events goes through the same functions. They change nothing that they gave before.

use serde::{Deserialize, Deserializer};

use crate::text::{is_invisible, plain, short_line};

/// What stands for a name of which nothing is left to see.
const NO_NAME: &str = "(no name)";

/// Reads the name of a check, a commit status, a step, or a person, which nothing is looked
/// up by: one line without escape sequences, and not too long.
///
/// # Errors
///
/// Fails if it is not a string.
pub fn name<'de, D: Deserializer<'de>>(deserializer: D) -> Result<String, D::Error> {
    String::deserialize(deserializer).map(|raw| short(&raw))
}

fn short(raw: &str) -> String {
    // The cut can leave a blank at the end.
    seen(short_line(raw).trim_end().to_owned())
}

/// [`exact`] for a field that can be `null`.
///
/// # Errors
///
/// Fails if it is not a string or `null`.
pub fn some_exact<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<String>, D::Error> {
    Option::<String>::deserialize(deserializer).map(|raw| raw.map(|raw| line(&raw)))
}

/// [`exact`] for the names of files.
///
/// # Errors
///
/// Fails if it is not a list of strings or `null`.
pub fn some_files<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Vec<String>>, D::Error> {
    Option::<Vec<String>>::deserialize(deserializer).map(|raw| raw.map(|raw| lines(&raw)))
}

/// [`some_files`] for a field that cannot be `null`.
///
/// # Errors
///
/// Fails if it is not a list of strings.
pub fn files<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<String>, D::Error> {
    Vec::<String>::deserialize(deserializer).map(|raw| lines(&raw))
}

/// [`line`] for each of `names`.
#[must_use]
pub fn lines(names: &[String]) -> Vec<String> {
    names.iter().map(|name| line(name)).collect()
}

/// The name of a branch or a file on one line. Git and the agent find them by it, so it keeps
/// its blanks, its tabs, and its length. Only what would begin a line or control a terminal
/// is changed.
#[must_use]
pub fn line(raw: &str) -> String {
    seen(plain(raw).replace('\n', " "))
}

/// Reads the address of a page that whoever made a check chose. An address has no blanks, so
/// none stay, and one of which nothing else is left is none.
///
/// # Errors
///
/// Fails if it is not a string or `null`.
pub fn address<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<String>, D::Error> {
    let raw: Option<String> = Option::deserialize(deserializer)?;
    let address = raw.map(|raw| plain(&raw).split_whitespace().collect::<String>());
    Ok(address.filter(|address| !address.is_empty()))
}

/// `name`, or [`NO_NAME`] if it shows nothing.
fn seen(name: String) -> String {
    let shows_nothing = |char: char| char.is_whitespace() || is_invisible(char);
    if name.chars().all(shows_nothing) {
        NO_NAME.to_owned()
    } else {
        name
    }
}

/// Reads the name of a branch or a file, as [`line`] gives it.
///
/// # Errors
///
/// Fails if it is not a string.
pub fn exact<'de, D: Deserializer<'de>>(deserializer: D) -> Result<String, D::Error> {
    String::deserialize(deserializer).map(|raw| line(&raw))
}

#[cfg(test)]
mod tests;
