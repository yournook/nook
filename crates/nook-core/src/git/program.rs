//! Which file is started for `git`, so that the version of the same one is asked for only once.
//!
//! That holds only for Git itself. A script, or a program that looks for the real one, such as those
//! of mise and asdf or `/usr/bin/git` of macOS, can start another Git without being changed. Git
//! has itself among its own commands too, in `git-core` next to the directory that it is in, and
//! none of the others is there. If it is somewhere else, or if anything is unclear, the version is
//! asked for each time.

use std::ffi::OsStr;
use std::fs::{self, File, Metadata};
use std::io::{ErrorKind, Read as _};
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};
use std::{collections::BTreeMap, env};

use rustix::fs::{Access, access};

/// Where Git has its own commands, next to the directory with the programs.
const COMMANDS: [&str; 2] = ["libexec/git-core/git", "lib/git-core/git"];

/// How a program starts on Linux, on macOS, and on macOS for several kinds of processors.
const COMPILED: [[u8; 4]; 3] = [
    *b"\x7fELF",
    [0xcf, 0xfa, 0xed, 0xfe],
    [0xca, 0xfe, 0xba, 0xbe],
];

/// A file that is Git itself, as it is at one time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Program {
    /// Without links.
    path: PathBuf,
    state: State,
}

/// What differs once another file is in the place of a program, or once that was written to.
#[derive(Debug, Clone, PartialEq, Eq)]
struct State {
    file: (u64, u64),
    size: u64,
    changed: (i64, i64),
}

impl State {
    fn of(found: &Metadata) -> Self {
        Self {
            file: (found.dev(), found.ino()),
            size: found.size(),
            changed: (found.ctime(), found.ctime_nsec()),
        }
    }
}

impl Program {
    /// The one that is started for `git` with this `PATH`. `None` if it is not Git itself, or if
    /// nobody can tell.
    pub(super) fn find(path: &OsStr) -> Option<Self> {
        for dir in env::split_paths(path) {
            // It would depend on the directory of the process.
            if !dir.is_absolute() {
                return None;
            }
            let git = dir.join("git");
            match fs::metadata(&git) {
                Ok(found) => return Self::at(&git, &found),
                Err(error)
                    if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {}
                Err(_) => return None,
            }
        }
        None
    }

    fn at(git: &Path, found: &Metadata) -> Option<Self> {
        // The system would go on to the next directory.
        if !found.is_file() || access(git, Access::EXEC_OK).is_err() {
            return None;
        }
        let path = git.canonicalize().ok()?;
        let state = State::of(found);
        let around = path.parent()?.parent()?;
        let is_command = COMMANDS.iter().any(|command| {
            fs::metadata(around.join(command)).is_ok_and(|it| State::of(&it).file == state.file)
        });
        // A script that somebody put in the place of Git is among the commands too if those are links.
        (is_command && is_compiled(&path)?).then_some(Self { path, state })
    }
}

/// Whether the file at `path` is a compiled program, or `None` if it cannot be read. A script does
/// not need a first line that says so.
fn is_compiled(path: &Path) -> Option<bool> {
    let mut start = [0; 4];
    File::open(path).ok()?.read_exact(&mut start).ok()?;
    Some(COMPILED.contains(&start))
}

/// The programs whose version was good enough, each as it was right before it was asked.
#[derive(Debug, Default)]
pub(super) struct Known(BTreeMap<PathBuf, State>);

impl Known {
    pub(super) const fn new() -> Self {
        Self(BTreeMap::new())
    }

    pub(super) fn has(&self, program: &Program) -> bool {
        self.0.get(&program.path) == Some(&program.state)
    }

    pub(super) fn add(&mut self, program: Program) {
        self.0.insert(program.path, program.state);
    }
}

#[cfg(test)]
mod tests;
