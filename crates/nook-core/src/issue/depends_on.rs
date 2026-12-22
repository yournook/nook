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
mod tests {
    use super::depends_on;

    /// The issues as `#12` or `owner/name#12`.
    fn found(body: &str) -> Vec<String> {
        let found = depends_on(body, "yournook/app").into_iter();
        found
            .map(|issue| format!("{}#{}", issue.repository.unwrap_or_default(), issue.number))
            .collect()
    }

    #[test]
    fn every_way_to_name_an_issue_is_read() {
        for (body, expected) in [
            ("Depends on #12", &["#12"][..]),
            (
                "Fix it.\r\n\r\n**Depends on:** #12, #13\r\n",
                &["#12", "#13"],
            ),
            ("- __depends on__: #12.\nDEPENDS ON #13", &["#12", "#13"]),
            ("### Depends on\n#12", &[]),
            ("Depends on #12 and #12", &["#12"]),
            ("Depends on YourNook/App#12 (#13)", &["#12", "#13"]),
            ("Depends on yournook/other#12", &["yournook/other#12"]),
            (
                "Depends on https://github.com/yournook/app/issues/12#issuecomment-3",
                &["#12"],
            ),
            (
                "* Depends on [the login](https://github.com/yournook/other/issues/12)",
                &["yournook/other#12"],
            ),
        ] {
            assert_eq!(found(body), expected, "{body}");
        }
    }

    #[test]
    fn what_only_looks_like_it_is_left_out() {
        for body in [
            "",
            "It depends on #12",
            "Needed by: #12",
            "Depends only #12",
            "Depends onto #12",
            "Depends on nothing",
            "Depends on #x, #, a#12, and #12a",
            "Depends on https://example.com/yournook/app/issues/12",
            "Depends on https://github.com/yournook/app/pull/12",
            "> Depends on #12",
            "Hängt von #12 ab",
        ] {
            assert_eq!(found(body), Vec::<String>::new(), "{body}");
        }
    }
}
