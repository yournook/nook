//! Finding what an issue depends on in its text.

use super::known::IssueRef;
use crate::github::parse_url;

const KEY: &str = "depends on";

/// The issues in the lines of `body` that begin with `Depends on`, for an issue of
/// `repository`. Markdown before it, as in `- **Depends on:** #12`, is no other beginning.
pub(super) fn depends_on(body: &str, repository: &str) -> Vec<IssueRef> {
    let mut found = Vec::new();
    for line in body.lines() {
        let line = line.trim_start_matches(|char: char| {
            char.is_whitespace() || matches!(char, '*' | '_' | '-' | '+' | '#')
        });
        let Some((key, rest)) = line.split_at_checked(KEY.len()) else {
            continue;
        };
        if !key.eq_ignore_ascii_case(KEY) || rest.starts_with(char::is_alphanumeric) {
            continue;
        }
        let is_between = |char: char| char.is_whitespace() || "*,;()[]<>`".contains(char);
        for word in rest.split(is_between) {
            let word = word.trim_matches(|char| matches!(char, '.' | ':' | '_'));
            if let Some(issue) = reference(word, repository)
                && !found.contains(&issue)
            {
                found.push(issue);
            }
        }
    }
    found
}

/// The issue that `word` names as `#12`, as `owner/name#12`, or with its page.
fn reference(word: &str, repository: &str) -> Option<IssueRef> {
    let (named, number) = if let Some((url, rest)) = word.split_once("/issues/") {
        let end = rest.find(['#', '?', '/']).unwrap_or(rest.len());
        (Some(parse_url(url)?), &rest[..end])
    } else {
        let (name, number) = word.split_once('#')?;
        let page = || parse_url(&format!("https://github.com/{name}"));
        let named = if name.is_empty() { None } else { Some(page()?) };
        (named, number)
    };
    Some(IssueRef::new(named, number.parse().ok()?, repository))
}

impl IssueRef {
    /// The issue `number` of the repository `named`, as an issue of `repository` names it.
    pub(super) fn new(named: Option<String>, number: u64, repository: &str) -> Self {
        Self {
            repository: named.filter(|named| !named.eq_ignore_ascii_case(repository)),
            number,
        }
    }
}

#[cfg(test)]
mod tests;
