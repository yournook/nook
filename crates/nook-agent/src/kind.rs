//! The kinds of agents that Nook knows.

use std::fmt;
use std::ops::Deref;
use std::path::Path;
use std::str::FromStr;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::Adapter;
use crate::claude_code::ClaudeCode;
use crate::codex::Codex;
use crate::opencode::OpenCode;

/// Every kind that the user can name. The first is the one that `nook init` writes unless the
/// user chooses another one.
const ADAPTERS: &[&dyn Adapter] = &[&ClaudeCode, &Codex, &OpenCode];

/// The kind of an agent, which is its [`Adapter`]. In files and messages it is the name of
/// that.
#[derive(Clone, Copy)]
pub struct Kind(&'static dyn Adapter);

impl Kind {
    /// The kind that `adapter` is about. A user can name it only if it is in `ADAPTERS` too.
    #[must_use]
    pub const fn new(adapter: &'static dyn Adapter) -> Self {
        Self(adapter)
    }

    /// Every kind that the user can name, always in the same order.
    pub fn all() -> impl Iterator<Item = Self> {
        ADAPTERS.iter().copied().map(Self)
    }

    /// The kind of the agent that `nook init` writes unless the user chooses another one.
    #[must_use]
    pub fn of_template() -> Self {
        Self(ADAPTERS[0])
    }

    /// The kind whose installed program `command` is. An agent without a kind probably is of
    /// that kind, but nobody knows, because a wrapper can have any name. A relative path
    /// names a wrapper in the worktree.
    #[must_use]
    pub fn suggested(command: &str) -> Option<Self> {
        let path = Path::new(command);
        Self::all().find(|kind| {
            let program = kind.program();
            path.file_name().is_some_and(|name| name == program)
                && (path.is_absolute() || command == program)
        })
    }
}

impl Deref for Kind {
    type Target = dyn Adapter;

    fn deref(&self) -> &Self::Target {
        self.0
    }
}

impl PartialEq for Kind {
    fn eq(&self, other: &Self) -> bool {
        self.name() == other.name()
    }
}

impl Eq for Kind {}

impl fmt::Debug for Kind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Kind({:?})", self.name())
    }
}

/// A `kind` that Nook does not know.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnknownKind(String);

impl fmt::Display for UnknownKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let known: Vec<_> = Kind::all()
            .map(|kind| format!("{:?}", kind.name()))
            .collect();
        write!(
            f,
            "unknown kind {:?}, expected one of: {}; an agent of any other kind has no `kind`",
            self.0,
            known.join(", ")
        )
    }
}

impl std::error::Error for UnknownKind {}

impl FromStr for Kind {
    type Err = UnknownKind;

    fn from_str(name: &str) -> Result<Self, UnknownKind> {
        Self::all()
            .find(|kind| kind.name() == name)
            .ok_or_else(|| UnknownKind(name.to_owned()))
    }
}

impl Serialize for Kind {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.name())
    }
}

impl<'de> Deserialize<'de> for Kind {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let name = String::deserialize(deserializer)?;
        name.parse().map_err(serde::de::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use super::Kind;
    use crate::{Adapter, Sandbox};

    #[test]
    fn a_kind_is_its_name_and_an_unknown_one_lists_those_that_there_are() {
        let kind: Kind = "claude-code".parse().unwrap();
        assert_eq!(serde_json::to_value(kind).unwrap(), "claude-code");
        let read: Kind = serde_json::from_value("claude-code".into()).unwrap();
        assert_eq!(read, kind);
        assert_eq!(format!("{kind:?}"), "Kind(\"claude-code\")");
        for name in ["claude", "Claude-Code", ""] {
            let expected = format!(
                "unknown kind {name:?}, expected one of: \"claude-code\", \"codex\", \"opencode\"; \
                 an agent of any other kind has no `kind`"
            );
            assert_eq!(name.parse::<Kind>().unwrap_err().to_string(), expected);
            let error = serde_json::from_value::<Kind>(name.into()).unwrap_err();
            assert_eq!(error.to_string(), expected);
        }
    }

    #[test]
    fn only_a_kind_that_prints_messages_for_programs_finds_one_in_its_output() {
        for kind in Kind::all().filter(|kind| kind.name() != "codex") {
            assert_eq!(kind.last_message(b"Done.\n"), None, "{kind:?}");
        }
    }

    #[test]
    fn homes_share_no_login_no_conversation_and_nothing_about_the_account() {
        let private = [
            // Claude Code
            ".claude.json",
            ".credentials.json",
            "history.jsonl",
            "projects",
            "sessions",
            // Codex
            "auth.json",
            "archived_sessions",
        ];
        let mut names = Vec::new();
        for kind in Kind::all() {
            let Some(login) = kind.login() else { continue };
            names.push(kind.name());
            for name in login.shared {
                assert!(!private.contains(name), "{kind:?}: {name}");
                // One entry of the home itself, so that a link in it leads nowhere else.
                assert!(!name.contains('/') && *name != "..", "{kind:?}: {name}");
            }
            assert_eq!(login.variables().next(), Some(login.home));
            assert_eq!(login.variables().count(), login.deciding.len() + 1);
        }
        assert_eq!(names, ["claude-code", "codex"]);
    }

    #[test]
    fn only_the_installed_program_suggests_a_kind() {
        for (command, name) in [
            ("claude", "claude-code"),
            ("/opt/bin/claude", "claude-code"),
            ("codex", "codex"),
            ("opencode", "opencode"),
        ] {
            let kind = Kind::suggested(command).map(|kind| kind.name());
            assert_eq!(kind, Some(name), "{command}");
        }
        for command in [
            "other",
            "bin/claude",
            "./claude",
            "/opt/claude/run",
            "claude2",
            "",
        ] {
            assert_eq!(Kind::suggested(command), None, "{command}");
        }
    }

    #[derive(Debug)]
    struct Other;

    impl Adapter for Other {
        fn name(&self) -> &'static str {
            "other"
        }

        fn title(&self) -> &'static str {
            "Other"
        }

        fn program(&self) -> &'static str {
            "other"
        }

        fn settings(&self) -> &'static str {
            ".other"
        }

        fn template(&self, _: &[&str], _: &Sandbox) -> String {
            String::new()
        }
    }

    #[test]
    fn kinds_are_told_apart_by_their_names() {
        assert_ne!(Kind::new(&Other), Kind::of_template());
        assert_eq!(Kind::new(&Other), Kind::new(&Other));
    }
}
