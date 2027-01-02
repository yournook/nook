//! Git logs each move of a branch in the reflog of that branch. If the command ran in a worktree
//! that has the branch checked out, Git writes the same line to the reflog of `HEAD` of that
//! worktree.
//!
//! This says where a command ran, not who ran it. An agent that runs Git in another worktree, or
//! writes to the reflogs, is not found out.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use nook_protocol::event::RefChange;

use crate::repository::task_git::TaskGit;

#[derive(Debug)]
pub(super) struct OtherWorktrees {
    common_dir: PathBuf,
    git_dirs: Vec<PathBuf>,
}

impl OtherWorktrees {
    /// Without that of `git`, which [`TaskGit::reopen`] found to be one of the repository.
    pub(super) fn find(git: &TaskGit) -> Self {
        let (common_dir, own) = (git.common_dir().to_path_buf(), git.git_dir());
        let linked = fs::read_dir(common_dir.join("worktrees"))
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| entry.path())
            // `own` is one of these directories too, see `TaskGit::reopen`.
            .filter(|git_dir| git_dir.file_name() != own.file_name());
        let git_dirs = std::iter::once(common_dir.clone()).chain(linked).collect();
        Self {
            common_dir,
            git_dirs,
        }
    }

    /// Whether only commands that ran in these worktrees while they had it checked out moved the
    /// branch. A reflog that is missing or cannot be read proves nothing.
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
        // Goes back from `new` to `old`. The branch may have moved again since.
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

/// A `line` starts with the old and the new commit.
fn leads_to(line: &str, commit: &str) -> bool {
    line.split(' ').nth(1) == Some(commit)
}

#[cfg(test)]
mod tests;
