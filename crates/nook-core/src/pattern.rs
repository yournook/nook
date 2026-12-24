//! Patterns for the paths of files in a repository.

mod overlap;

use std::fmt;
use std::str::FromStr;

use glob::{MatchOptions, Pattern};
use serde::{Deserialize, Serialize};

/// A pattern such as `docs/spec/**` for paths relative to the root of the
/// repository, with `/` between their parts.
///
/// - `*` and `?` match any characters and one character, but no `/`.
/// - `**` as a whole part matches any number of directories, and at the end
///   everything below.
/// - `[ab]` matches one of the characters, so `[*]` matches only a `*`.
/// - A pattern also matches every file below a directory that it names. If its
///   last part has a `*`, only with a `/` at the end, so that `docs/*` does not
///   mean the same as `docs/**`.
///
/// The letters A to Z match in either case, because a path in another case is
/// the same file on a file system such as the default one of macOS.
///
/// A pattern is stored as its text with the configuration of a task, so one
/// that is valid now must stay valid.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(into = "String", try_from = "String")]
pub struct PathPattern {
    text: String,
    /// The path matches if one of these does.
    globs: Vec<Pattern>,
}

const OPTIONS: MatchOptions = MatchOptions {
    case_sensitive: false,
    require_literal_separator: true,
    require_literal_leading_dot: false,
};

/// Why a text is not a [`PathPattern`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("invalid pattern {text:?}: {problem}")]
pub struct InvalidPattern {
    text: String,
    problem: String,
}

impl PathPattern {
    /// Whether the pattern matches the file at `path`, which is relative to the
    /// root of the repository.
    #[must_use]
    pub fn matches(&self, path: &str) -> bool {
        self.globs
            .iter()
            .any(|glob| glob.matches_with(path, OPTIONS))
    }

    /// Whether there can be a file that this pattern and `other` both match. If that is not
    /// sure, such as for `[a-m]` and `[n-z]`, it says yes.
    #[must_use]
    pub(crate) fn may_overlap(&self, other: &Self) -> bool {
        overlap::may_overlap(&self.globs, &other.globs)
    }
}

impl FromStr for PathPattern {
    type Err = InvalidPattern;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let invalid = |problem: &str| InvalidPattern {
            text: text.to_owned(),
            problem: problem.to_owned(),
        };
        if text.is_empty() {
            return Err(invalid("must not be empty"));
        }
        if text.starts_with('/') {
            return Err(invalid(
                "must be relative to the root of the repository, without a `/` at the start",
            ));
        }
        // Other tools give these a meaning. Here they would match only themselves,
        // and the pattern would silently miss the files that it is meant for.
        if text.contains(['{', '\\']) {
            return Err(invalid(
                "must not contain `{` or `\\`: write one pattern for each alternative, \
                 and `[*]` for a `*` in a name",
            ));
        }
        let (path, only_below) = match text.strip_suffix('/') {
            Some(path) => (path, true),
            None => (text, false),
        };
        if path.split('/').any(|part| matches!(part, "" | "." | "..")) {
            return Err(invalid("must not have an empty, `.`, or `..` part"));
        }
        let last = path.rsplit('/').next().unwrap_or_default();

        let mut globs = Vec::new();
        if !only_below {
            globs.push(path.to_owned());
        }
        if only_below || !last.contains('*') {
            globs.push(format!("{path}/**"));
        }
        let globs = globs
            .iter()
            .map(|glob| Pattern::new(glob))
            .collect::<Result<_, _>>()
            .map_err(|error| invalid(error.msg))?;
        Ok(Self {
            text: text.to_owned(),
            globs,
        })
    }
}

impl PartialEq for PathPattern {
    fn eq(&self, other: &Self) -> bool {
        self.text == other.text
    }
}

impl Eq for PathPattern {}

impl fmt::Display for PathPattern {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.text)
    }
}

impl From<PathPattern> for String {
    fn from(pattern: PathPattern) -> Self {
        pattern.text
    }
}

impl TryFrom<String> for PathPattern {
    type Error = InvalidPattern;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        text.parse()
    }
}

#[cfg(test)]
mod tests {
    use super::PathPattern;

    #[test]
    fn a_pattern_matches_these_paths_and_not_those() {
        let rows: &[(&str, &[&str], &[&str])] = &[
            // `*` stays in one directory.
            ("*.md", &["a.md", ".md"], &["docs/a.md", "a.mdx"]),
            ("docs/*", &["docs/a.md"], &["docs/spec/a.md", "docs"]),
            (
                "crates/*/Cargo.toml",
                &["crates/core/Cargo.toml"],
                &["crates/Cargo.toml", "crates/a/b/Cargo.toml"],
            ),
            // `**` goes through any number of them.
            (
                "docs/spec/**",
                &["docs/spec/a.md", "docs/spec/b/c.md", "docs/spec/a\nb.md"],
                &["docs/specs/a.md", "docs/a.md", "other/docs/spec/a.md"],
            ),
            (
                "**/*.sql",
                &["a.sql", "db/a.sql", "db/new/a.sql"],
                &["a.sql.md"],
            ),
            ("db/**/a.sql", &["db/a.sql", "db/x/y/a.sql"], &["a.sql"]),
            ("**", &["a", "a/b/c"], &[]),
            // An exact file.
            (
                "Cargo.lock",
                &["Cargo.lock"],
                &["crates/Cargo.lock", "Cargo.lock.bak", "Cargo_lock"],
            ),
            // A directory.
            (
                "docs/spec",
                &["docs/spec/a.md", "docs/spec/b/c.md", "docs/spec"],
                &["docs/spec.md", "docs/a.md"],
            ),
            (
                "docs/spec/",
                &["docs/spec/a.md", "docs/spec/b/c.md"],
                &["docs/spec", "docs/spec.md"],
            ),
            (
                "crates/*/",
                &["crates/core/a.rs", "crates/core/src/a.rs"],
                &["crates/README.md"],
            ),
            // A file whose name contains a glob character.
            ("app/[[]id[]]/**", &["app/[id]/page.tsx"], &["app/i/a"]),
            ("a[*].md", &["a*.md"], &["ab.md"]),
            ("a?.md", &["a*.md", "ab.md"], &["a.md", "a/.md"]),
            ("docs/*", &["docs/[a].md", "docs/*", "docs/{a,b}"], &[]),
            ("v[12]/a", &["v1/a", "v2/a"], &["v3/a"]),
            // Upper and lower case.
            ("docs/spec/**", &["Docs/SPEC/a.md"], &[]),
            ("README.md", &["readme.MD"], &[]),
            // Other scripts.
            ("仕様/*.md", &["仕様/画面.md"], &["仕様/画面/一覧.md"]),
            ("仕様?.md", &["仕様書.md"], &["仕様.md", "仕様書類.md"]),
            ("[仕様].md", &["仕.md"], &["書.md"]),
        ];
        for (pattern, matching, others) in rows {
            let parsed: PathPattern = pattern.parse().expect("the pattern is valid");
            for path in *matching {
                assert!(parsed.matches(path), "{pattern:?} should match {path:?}");
            }
            for path in *others {
                assert!(!parsed.matches(path), "{pattern:?} matches {path:?}");
            }
        }
    }

    #[test]
    fn a_text_that_can_match_no_path_is_not_a_pattern() {
        for text in [
            "",
            "/",
            "/docs",
            "./docs",
            "docs/../a",
            "docs//a",
            "docs//",
            ".",
            "[a",
            "a***",
            "a**b",
            "a.{yml,yaml}",
            r"\[a\]",
        ] {
            let parsed = text.parse::<PathPattern>();
            assert!(parsed.is_err(), "{text:?} gives {parsed:?}");
        }
    }
}
