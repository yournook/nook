//! Decides whether a command line may create, move, or delete a branch or a tag.

use std::collections::{BTreeMap, VecDeque};

use crate::{Part, Reason, Word, git, take_apart};

/// The commands of Git that change no tag, and no branch but the one that is checked out where
/// they run.
const HARMLESS: &[&str] = &[
    "add",
    "apply",
    "blame",
    "cat-file",
    "check-ignore",
    "clean",
    "commit",
    "describe",
    "diff",
    "diff-tree",
    "for-each-ref",
    "format-patch",
    "grep",
    "help",
    "log",
    "ls-files",
    "ls-remote",
    "ls-tree",
    "merge-base",
    "mv",
    "restore",
    "rev-list",
    "rev-parse",
    "rm",
    "shortlog",
    "show",
    "show-ref",
    "status",
    "version",
];

/// The commands that are harmless if they have no other arguments than these.
const HARMLESS_WITH: &[(&str, &[&str])] = &[
    (
        "branch",
        &["--show-current", "--list", "-a", "-r", "-v", "-vv"],
    ),
    ("remote", &["-v"]),
    (
        "stash",
        &["push", "pop", "apply", "list", "show", "-u", "-p"],
    ),
    ("tag", &["--list", "-l"]),
    ("worktree", &["list", "--porcelain"]),
];

/// Other programs that change branches, apart from those whose name starts with `git`.
const PROGRAMS: &[&str] = &["hub", "jj"];

/// The commands of `gh` that change local branches.
const GH: &[&str] = &["checkout", "co", "develop", "merge", "sync"];

/// The programs that run a script which was put together only when they start.
const SHELLS: &[&str] = &["eval", "sh", "bash", "dash", "ksh", "zsh"];

/// How many aliases of Git are looked up for one line, because they can name each other.
const LOOKUPS: usize = 100;

/// Whether `line` runs something that can change another branch than the one that is checked
/// out, or a tag. `aliases` are those of Git, as for [`Rules::check`](crate::Rules::check).
///
/// If that is not clear, it can. But a program or a script in a file is only known by its name,
/// so what `make` or `./release.sh` does is not seen.
#[must_use]
pub fn may_change_refs(line: &str, aliases: &BTreeMap<String, String>) -> bool {
    // A branch is also a file that any program can write.
    if line.contains(".git/") || line.contains("refs/") {
        return true;
    }
    let mut lookups = LOOKUPS;
    let mut parts = VecDeque::from(take_apart(line));
    while let Some(part) = parts.pop_front() {
        let words = match part {
            Part::Command(words) => words,
            Part::Unknown { reason, text } => {
                if is_suspect(reason, &text) {
                    return true;
                }
                continue;
            }
        };
        let Some(call) = git::Command::read(&words) else {
            if is_other_program(&words) {
                return true;
            }
            continue;
        };
        if call.is_harmless() {
            continue;
        }
        let Some(runs) = call.runs(aliases) else {
            return true;
        };
        let Some(left) = lookups.checked_sub(1) else {
            return true;
        };
        lookups = left;
        parts.extend(runs);
    }
    false
}

impl git::Command<'_> {
    fn is_harmless(&self) -> bool {
        let Some((name, arguments)) = self.command() else {
            // As `git --version`.
            return true;
        };
        let Word::Known(name) = name else {
            return false;
        };
        // It moves the branch that is checked out there.
        if name == "commit" && self.names_place() {
            return false;
        }
        let only = HARMLESS_WITH.iter().find(|(other, _)| other == name);
        HARMLESS.contains(&name.as_str())
            || only.is_some_and(|(_, allowed)| {
                arguments.iter().all(
                    |word| matches!(word, Word::Known(text) if allowed.contains(&text.as_str())),
                )
            })
    }
}

/// Whether a part that cannot be known may change a branch.
fn is_suspect(reason: Reason, text: &str) -> bool {
    let program = text.split(' ').next().unwrap_or_default();
    match reason {
        Reason::ProgramName | Reason::StandardInput | Reason::TooDeep => true,
        Reason::Script if SHELLS.contains(&name_of(program)) => true,
        Reason::Script | Reason::ScriptFile | Reason::Option | Reason::Syntax => {
            text.contains("git")
        }
    }
}

/// Whether the words call another program than Git that changes branches.
fn is_other_program(words: &[Word]) -> bool {
    let Some((program, arguments)) = words.split_first() else {
        return false;
    };
    match name_of(program.text()) {
        "gh" => arguments.iter().any(|word| match word {
            Word::Known(text) => GH.contains(&text.as_str()),
            Word::Unknown(_) => true,
        }),
        name => name.starts_with("git") || PROGRAMS.contains(&name),
    }
}

fn name_of(program: &str) -> &str {
    program.rsplit('/').next().unwrap_or(program)
}
