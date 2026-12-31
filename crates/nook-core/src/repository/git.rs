//! Running git as a subprocess.

pub(crate) mod half_made;
mod merge;
mod printed;
mod program;
mod version;

use std::ffi::OsStr;
use std::fmt;
use std::fs::File;
use std::os::unix::ffi::OsStrExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::thread::sleep;

use crate::Error;
use crate::system::environment::Environment;
use crate::system::supervisor::git_group;

pub(crate) use merge::{merge, merge_tree, merge_with};
pub(crate) use printed::Printed;
pub(crate) use version::ensure_new_enough;

/// Names the only protocols with which git may fetch, whatever the settings say.
pub(crate) const PROTOCOLS: &str = "GIT_ALLOW_PROTOCOL";

/// Settings for a patch that do not depend on those of the user or the repository.
pub(crate) const PATCH_SETTINGS: [&str; 4] = [
    "-c",
    "core.attributesFile=/dev/null",
    "-c",
    "diff.suppressBlankEmpty=false",
];

/// Variables that would make git use a repository other than the one `-C`
/// points to, when inherited from the environment.
const GIT_LOCATION_VARS: [&str; 7] = [
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_COMMON_DIR",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_NAMESPACE",
];

/// Options with which `git diff-tree` prints a patch that does not depend on the
/// settings of the user or the repository. A renamed file is a deleted and an
/// added one.
pub(crate) const PATCH_OPTIONS: [&str; 6] = [
    "-r",
    "--patch",
    "--no-renames",
    "--no-ext-diff",
    "--no-textconv",
    "--ignore-submodules=none",
];

/// Whether the hooks of the repository and of the user run.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Hooks {
    /// They do not, because the agent may have written them. Git has hooks for most of
    /// what it does, `post-index-change` even for `git status`.
    Off,
    /// They do. A push needs them, for example for Git LFS, and a new worktree gets what
    /// `git worktree add` would give it by hand.
    On,
}

/// One call of git. An error names it by the arguments that its caller gave.
///
/// Every process of git that nook starts is made in [`Git::new`], which decides what it
/// gets to see.
#[derive(Debug)]
pub(crate) struct Git {
    command: Command,
    /// How many arguments are not from the caller.
    set_up: usize,
    /// What git reads, if it reads anything.
    input: Option<File>,
    reads_worktrees: bool,
}

/// Git in `dir` with `args`, without hooks.
pub(crate) fn git(dir: &Path, args: impl IntoIterator<Item: AsRef<OsStr>>) -> Git {
    Git::new(Hooks::Off, None, dir).args(args)
}

/// Git in `dir` with `args` that talks to a remote, with exactly `environment`. It fails
/// where it would ask for a password.
pub(crate) fn git_with_remote(
    hooks: Hooks,
    environment: &Environment,
    dir: &Path,
    args: impl IntoIterator<Item: AsRef<OsStr>>,
) -> Command {
    Git::new(hooks, Some(environment), dir)
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .command
}

impl Git {
    /// Git in `dir`, with `environment` or else that of nook, but never with another
    /// repository than that of `dir`.
    ///
    /// Git's messages are kept untranslated so that callers can recognize them
    /// and so that the details nook reports are in one language.
    pub(crate) fn new(hooks: Hooks, environment: Option<&Environment>, dir: &Path) -> Self {
        // One with an environment is the Git of the tasks, and a hook of the user can need what
        // the one in the PATH sets.
        let mut command = match (hooks, environment) {
            (Hooks::Off, None) => Command::new(program::of_nook()),
            _ => Command::new(program::GIT),
        };
        if let Some(environment) = environment {
            environment.apply_alone(&mut command);
        } else {
            // The unit tests may run in a task of Nook, whose options for the Git of the
            // agent would hold for the repositories of the tests too.
            #[cfg(test)]
            for name in [
                crate::repository::no_push::COUNT,
                crate::repository::no_push::SYSTEM,
            ] {
                command.env_remove(name);
            }
        }
        for var in GIT_LOCATION_VARS {
            command.env_remove(var);
        }
        command
            .env("LC_ALL", "C")
            // Objects are what their hash says, whatever `refs/replace` and
            // `info/grafts` put in their place.
            .env("GIT_NO_REPLACE_OBJECTS", "1")
            .env("GIT_GRAFT_FILE", "/dev/null")
            .arg("-C")
            .arg(dir);
        let git = Self {
            command,
            set_up: 0,
            input: None,
            reads_worktrees: false,
        };
        let git = git.settings(&[
            // Said about each graft file, and it would be the reason of every failure.
            "advice.graftFileDeprecated=false",
            // A cache of the parents of each commit, which the agent can write.
            "core.commitGraph=false",
            // A program from the configuration of the repository, which would run
            // outside the process group of any task.
            "core.fsmonitor=false",
        ]);
        match hooks {
            Hooks::Off => git.settings(&["core.hooksPath=/dev/null"]),
            Hooks::On => git,
        }
    }

    /// Sets each `<name>=<value>`, whatever the configuration says. Errors do not name
    /// them. This has to come before the arguments.
    pub(crate) fn settings(mut self, settings: &[&str]) -> Self {
        for setting in settings {
            self.command.args(["-c", setting]);
        }
        self.set_up = self.command.get_args().len();
        self
    }

    /// Adds `args`.
    pub(crate) fn args(mut self, args: impl IntoIterator<Item: AsRef<OsStr>>) -> Self {
        self.command.args(args);
        self
    }

    /// Sets the variable `name`.
    pub(crate) fn env(mut self, name: &str, value: impl AsRef<OsStr>) -> Self {
        self.command.env(name, value);
        self
    }

    /// Lets git read `input`.
    pub(crate) fn input(mut self, input: File) -> Self {
        self.input = Some(input);
        self
    }

    /// Says that git reads every worktree of the repository for this, as it does to list, add, or
    /// remove one, and with `--all` without `--single-worktree`. It is run again while one of them is
    /// [`half_made`], so it must have changed nothing if it fails that way.
    pub(crate) fn reads_worktrees(mut self) -> Self {
        self.reads_worktrees = true;
        self
    }

    /// Takes the attributes of the files from `commit`, which can also be a tree, and not
    /// from the worktree, where the agent could change them.
    pub(crate) fn attributes_from(self, commit: &str) -> Self {
        self.env("GIT_ATTR_SOURCE", commit)
    }

    /// The error of this call with the reason `detail`.
    pub(crate) fn failed(&self, detail: impl fmt::Display) -> Error {
        let args = self.command.get_args().skip(self.set_up);
        let args: Vec<_> = args.map(OsStr::to_string_lossy).collect();
        Error::git(&args.join(" "), detail)
    }

    /// The error of this call with what git said in `output`.
    pub(crate) fn failure(&self, output: &Output) -> Error {
        self.failed(String::from_utf8_lossy(&output.stderr).trim())
    }

    /// Runs git and returns its output whatever its exit status. Fails only if git cannot
    /// be started.
    pub(crate) fn output(&mut self) -> Result<Output, Error> {
        let reads_worktrees = self.reads_worktrees;
        let run = || {
            let input = self.input.take().map_or_else(Stdio::null, Stdio::from);
            let output = git_group::output(&mut self.command, input);
            output.map_err(|error| self.failed(error))
        };
        half_made::until_whole(run, |wait| {
            if reads_worktrees {
                sleep(wait);
            }
            reads_worktrees
        })
    }

    /// What git prints.
    pub(crate) fn bytes(mut self) -> Result<Vec<u8>, Error> {
        let output = self.output()?;
        if output.status.success() {
            Ok(output.stdout)
        } else {
            Err(self.failure(&output))
        }
    }

    /// Runs git for what it does.
    pub(crate) fn run(self) -> Result<(), Error> {
        self.bytes().map(drop)
    }

    /// What git prints, as text.
    pub(crate) fn text(self) -> Result<String, Error> {
        self.bytes()
            .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
    }

    /// The path that git prints, also if it is not UTF-8.
    pub(crate) fn path(self) -> Result<PathBuf, Error> {
        let printed = self.bytes()?;
        let path = printed.strip_suffix(b"\n").unwrap_or(&printed);
        Ok(OsStr::from_bytes(path).into())
    }

    /// The entries that git prints with a zero byte after each, as it does with `-z`.
    pub(crate) fn entries(self) -> Result<Vec<String>, Error> {
        let text = self.text()?;
        Ok(text.split_terminator('\0').map(str::to_owned).collect())
    }

    /// What git prints, or `None` if it exits with status 1, which the commands used here
    /// reserve for "not found".
    pub(crate) fn find(mut self) -> Result<Option<Vec<u8>>, Error> {
        let output = self.output()?;
        match output.status.code() {
            Some(0) => Ok(Some(output.stdout)),
            Some(1) => Ok(None),
            _ => Err(self.failure(&output)),
        }
    }

    /// Whether git exits with status 0, and not with status 1.
    pub(crate) fn succeeds(self) -> Result<bool, Error> {
        self.find().map(|found| found.is_some())
    }

    /// Like [`find`](Self::find), but returns the trimmed output and treats empty output
    /// as "not found".
    pub(crate) fn line(self) -> Result<Option<String>, Error> {
        Ok(self
            .find()?
            .map(|bytes| String::from_utf8_lossy(&bytes).trim().to_owned())
            .filter(|line| !line.is_empty()))
    }

    /// Like [`bytes`](Self::bytes), but reads at most `limit` bytes. Git is stopped if it
    /// has more.
    pub(crate) fn bytes_up_to(self, limit: usize) -> Result<Vec<u8>, Error> {
        self.stream(limit as u64, "")?.into_bytes()
    }
}

/// Lists what is not committed, and every untracked file by itself, not only the directory
/// that it is in. Each entry is a status and one path.
pub(crate) const STATUS: [&str; 5] = [
    "status",
    "--porcelain",
    "-z",
    "--untracked-files=all",
    "--no-renames",
];

/// The path in an entry of [`STATUS`], if it is untracked.
pub(crate) fn untracked_path(record: &str) -> Option<&Path> {
    record.strip_prefix("?? ").map(Path::new)
}

/// `entries` for an error, one on each line. A path in one may contain control characters,
/// even a newline.
pub(crate) fn listed(entries: &[impl AsRef<str>]) -> String {
    let lines = entries.iter();
    let lines = lines.map(|entry| entry.as_ref().replace(char::is_control, "?"));
    lines.collect::<Vec<_>>().join("\n")
}

/// `text` in which no URL has a user and a password, which must not be shown.
pub(crate) fn without_logins(text: &str) -> String {
    let mut parts = text.split("://");
    let mut shown = parts.next().unwrap_or_default().to_owned();
    for part in parts {
        let is_end = |char: char| char.is_whitespace() || "/?#".contains(char);
        let (host, rest) = part.split_at(part.find(is_end).unwrap_or(part.len()));
        let host = host.rsplit_once('@').map_or(host, |(_, host)| host);
        shown.extend(["://", host, rest]);
    }
    shown
}

#[cfg(test)]
mod tests;
