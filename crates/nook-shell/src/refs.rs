//! Decides whether a command line may create, move, or delete a branch or a tag.

use std::collections::{BTreeMap, VecDeque};

use crate::{Part, Reason, Word, git, name_of, take_apart};

/// The commands of Git that change no tag, and no branch but the one that is checked out where
/// they run.
const HARMLESS: &[&str] = &[
    "add",
    "apply",
    "archive",
    "blame",
    "cat-file",
    "check-attr",
    "check-ignore",
    "cherry",
    "clean",
    "commit",
    "count-objects",
    "describe",
    "diff",
    "diff-files",
    "diff-index",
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
    "merge-tree",
    "mv",
    "name-rev",
    "range-diff",
    "restore",
    "rev-list",
    "rev-parse",
    "rm",
    "shortlog",
    "show",
    "show-ref",
    "status",
    "var",
    "version",
    "whatchanged",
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

/// The commands that are harmless if all their arguments are known and are none of these.
const HARMLESS_WITHOUT: &[(&str, &[&str])] = &[("reflog", &["expire", "delete", "drop", "write"])];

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
/// so what `make` or `./release.sh` does is not seen. Code in a here-document can if it names
/// Git or a ref.
#[must_use]
pub fn may_change_refs(line: &str, aliases: &BTreeMap<String, String>) -> bool {
    if names_ref_file(line) {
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
            Part::Code(Word::Known(code)) if !names_git(&code) => continue,
            Part::Code(_) => return true,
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
        // Whether every argument is known, and is in the entry of `list` or is not.
        let all = |list: &[(&str, &[&str])], are_in: bool| {
            let found = list.iter().find(|(other, _)| other == name);
            found.is_some_and(|(_, words)| {
                arguments.iter().all(|word| match word {
                    Word::Known(text) => words.contains(&text.as_str()) == are_in,
                    Word::Unknown(_) => false,
                })
            })
        };
        HARMLESS.contains(&name.as_str())
            || all(HARMLESS_WITH, true)
            || all(HARMLESS_WITHOUT, false)
    }
}

/// Whether `text` may name a file of Git that is a branch or a tag, which any program can
/// write. `src/refs/mod.rs` is none, and `refs/$X` can be one.
fn names_ref_file(text: &str) -> bool {
    let is_kind = |after: &str| {
        let mut names = after.split(|char: char| !char.is_ascii_alphanumeric());
        let name = names.next().unwrap_or_default();
        ["heads", "tags"].iter().any(|kind| kind.starts_with(name))
    };
    text.contains(".git/") || text.split("refs/").skip(1).any(is_kind)
}

/// Whether `git` is a word of `code`, as in `["git", "pull"]`, and not in `digits` or `GitHub`.
/// Its case does not matter, as for [`name_of`].
fn names_git(code: &str) -> bool {
    let mut words = code.split(|char: char| char != '_' && !char.is_alphanumeric());
    words.any(|word| word.eq_ignore_ascii_case("git"))
}

/// Whether a part that cannot be known may change a branch.
fn is_suspect(reason: Reason, text: &str) -> bool {
    let program = text.split(' ').next().unwrap_or_default();
    match reason {
        Reason::ProgramName | Reason::StandardInput | Reason::TooDeep => true,
        Reason::Script if SHELLS.contains(&name_of(program).as_str()) => true,
        Reason::Script | Reason::ScriptFile | Reason::Option | Reason::Syntax => {
            text.contains("git") || names_git(text)
        }
    }
}

/// Whether the words call another program than Git that changes branches.
fn is_other_program(words: &[Word]) -> bool {
    let Some((program, arguments)) = words.split_first() else {
        return false;
    };
    match name_of(program.text()).as_str() {
        "gh" => arguments.iter().any(|word| match word {
            Word::Known(text) => GH.contains(&text.as_str()),
            Word::Unknown(_) => true,
        }),
        name => name.starts_with("git") || PROGRAMS.contains(&name),
    }
}
