//! The draft of an issue on GitHub from the note of an agent.

use std::path::Path;

use serde::{Deserialize, Serialize};

pub mod event;

/// An issue as Nook drafts it from a note, or as the user confirmed it. The answer to
/// [`Request::DraftIssue`](crate::protocol::Request::DraftIssue).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IssueDraft {
    /// The run whose note it is from.
    pub run: u32,
    /// The repository on GitHub, as `owner/name`.
    pub repository: String,
    /// The title.
    pub title: String,
    /// The text.
    pub body: String,
}

/// The words of `text` with a path in the folder `home`, which tells others the name of
/// the user and how their machine is set up. Each comes once, in the order of `text`.
#[must_use]
pub fn home_paths(text: &str, home: &Path) -> Vec<String> {
    let Some(home) = home.to_str().map(|home| home.trim_end_matches('/')) else {
        return Vec::new();
    };
    // The root, or a home of one letter, would be in every path.
    if home.len() < 2 {
        return Vec::new();
    }
    let quotes = |char: char| "\"'`()[]<>,;".contains(char);
    let mut found: Vec<String> = Vec::new();
    for word in text.split(|char: char| char.is_whitespace() || quotes(char)) {
        let Some(at) = word.find(home) else {
            continue;
        };
        let rest = &word[at + home.len()..];
        if (rest.is_empty() || rest.starts_with('/')) && !found.iter().any(|known| known == word) {
            found.push(word.to_owned());
        }
    }
    found
}

#[cfg(test)]
mod tests;
