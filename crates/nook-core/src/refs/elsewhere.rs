//! Telling a branch that moved in another worktree of the repository from one
//! that the agent moved.
//!
//! Git logs each move of a branch in the reflog of that branch. If the command
//! ran in a worktree that has the branch checked out, Git writes the same line to
//! the reflog of `HEAD` of that worktree. A `git update-ref` in the worktree of
//! the task writes only the first one.
//!
//! This says where a command ran, not who ran it. An agent that runs Git in
//! another worktree, or writes to the reflogs, is not found out.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use crate::Error;
use crate::event::RefChange;
use crate::git::run_git;

/// The worktrees of a repository, without the one of a task.
#[derive(Debug)]
pub(super) struct OtherWorktrees {
    common_dir: PathBuf,
    /// The Git directory of each worktree.
    git_dirs: Vec<PathBuf>,
}

impl OtherWorktrees {
    /// Finds the worktrees that `repo` has now. `own` is the Git directory of the
    /// worktree of the task.
    pub(super) fn find(repo: &Path, own: &Path) -> Result<Self, Error> {
        let args = ["rev-parse", "--path-format=absolute", "--git-common-dir"];
        let common_dir = PathBuf::from(run_git(repo, &args)?.trim_end_matches('\n'));
        let linked = fs::read_dir(common_dir.join("worktrees"))
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| entry.path())
            // `own` is one of these directories too, see `TaskGit::reopen`.
            .filter(|git_dir| git_dir.file_name() != own.file_name());
        let git_dirs = std::iter::once(common_dir.clone()).chain(linked).collect();
        Ok(Self {
            common_dir,
            git_dirs,
        })
    }

    /// Whether `change` is a branch that was moved only by commands that ran in
    /// these worktrees while they had it checked out. A reflog that is missing or
    /// cannot be read proves nothing.
    pub(super) fn moved(&self, change: &RefChange) -> bool {
        let (Some(old), Some(new)) = (&change.old, &change.new) else {
            return false;
        };
        if !change.name.starts_with("refs/heads/") {
            return false;
        }
        let read = |git_dir: &Path, name: &str| {
            let log = fs::read(git_dir.join("logs").join(name)).unwrap_or_default();
            String::from_utf8_lossy(&log).into_owned()
        };
        let heads: Vec<String> = self.git_dirs.iter().map(|dir| read(dir, "HEAD")).collect();
        let heads: HashSet<&str> = heads.iter().flat_map(|log| log.lines()).collect();
        let log = read(&self.common_dir, &change.name);
        // Back from `new` to `old`. The branch may have moved again since it was read.
        let mut at = new.as_str();
        for line in log.lines().rev().skip_while(|line| !leads_to(line, new)) {
            if !leads_to(line, at) || !heads.contains(line) {
                return false;
            }
            at = line.split(' ').next().unwrap_or_default();
            if at == old {
                return true;
            }
        }
        false
    }
}

/// Whether the branch held `commit` after the move in `line`, which starts with
/// the old and the new commit.
fn leads_to(line: &str, commit: &str) -> bool {
    line.split(' ').nth(1) == Some(commit)
}
