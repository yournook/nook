//! The commits of a task and the patches of its files, for a client that shows
//! them to a person.
//!
//! Everything is read from the objects of the repository, by the hashes that were
//! recorded, so it is what was checked, also after the worktree is gone. For the
//! patch that the gates get, see [`commit::run`](crate::commit::run).

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::Error;
use crate::git::{PATCH_OPTIONS, PATCH_SETTINGS, Printed, git};

/// The most bytes that are read of a patch, or of the messages of all commits of a task. A
/// longer patch ends with [`CUT`]. It is 64 MiB.
const LIMIT: usize = 67_108_864;

/// The end of a patch that is over [`LIMIT`].
const CUT: &str = "\n[nook: the rest of this patch is not shown]\n";

/// What the first line for a file in a patch begins with.
pub const FILE_HEADER: &[u8] = b"diff --git ";

/// The name in `a/<name> b/<name>`, which follows [`FILE_HEADER`]. Git puts both in
/// quotes if one has a special character. They are the same, because a renamed file
/// is two files here.
#[must_use]
pub fn name_in_header(names: &[u8]) -> &[u8] {
    let first = &names[..names.len() / 2];
    first
        .strip_prefix(b"\"a/")
        .and_then(|name| name.strip_suffix(b"\""))
        .or_else(|| first.strip_prefix(b"a/"))
        .unwrap_or(first)
}

/// A commit on the branch of a task.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskCommit {
    /// The full hash.
    pub hash: String,
    /// The whole message.
    pub message: String,
}

/// The commits that lead from `base_commit` to `commit`, the oldest first. A
/// merge counts as one commit, without those that it brought in. `repo` is any
/// path inside the repository.
///
/// # Errors
///
/// Fails if git cannot be run or does not know a commit, and if the messages are too long to
/// be kept in memory.
pub(crate) fn list(repo: &Path, base_commit: &str, commit: &str) -> Result<Vec<TaskCommit>, Error> {
    list_up_to(LIMIT, repo, base_commit, commit)
}

fn list_up_to(
    limit: usize,
    repo: &Path,
    base_commit: &str,
    commit: &str,
) -> Result<Vec<TaskCommit>, Error> {
    let commits = git(
        repo,
        [
            "-c",
            "log.showSignature=false",
            "log",
            "-z",
            "--first-parent",
            "--reverse",
            "--encoding=UTF-8",
            "--format=%H%n%B",
            &format!("{base_commit}..{commit}"),
        ],
    );
    let commits = commits.bytes_up_to(limit + 1)?;
    if commits.len() > limit {
        return Err(Error::other(
            "the messages of the commits are too long to be listed",
        ));
    }
    Ok(String::from_utf8_lossy(&commits)
        .split_terminator('\0')
        .filter_map(|entry| entry.split_once('\n'))
        .map(|(hash, message)| TaskCommit {
            hash: hash.to_owned(),
            message: message.trim_end().to_owned(),
        })
        .collect())
}

/// What `commit` changed against its first parent: a line
/// `<added>\t<deleted>\t<path>` for each file, an empty line, and the patch. A
/// binary file has `-` for both counts and no lines in the patch. The attributes
/// come from `base_commit`, so that the agent cannot hide the lines of a file.
///
/// # Errors
///
/// Fails if git cannot be run. If it does not know a commit, reading fails.
pub(crate) fn commit_patch(repo: &Path, base_commit: &str, commit: &str) -> Result<Printed, Error> {
    let options = [
        "--root",
        "--diff-merges=first-parent",
        "--no-commit-id",
        "--numstat",
        commit,
    ];
    patch(repo, base_commit, &options)
}

/// What changed in the file `path` between `base_commit` and `commit`, as a patch
/// like that of [`commit_patch`], without the counts.
///
/// # Errors
///
/// Fails if git cannot be run. If it does not know a commit, reading fails.
pub(crate) fn file_patch(
    repo: &Path,
    base_commit: &str,
    commit: &str,
    path: &str,
) -> Result<Printed, Error> {
    patch(repo, base_commit, &[base_commit, commit, "--", path])
}

fn patch(repo: &Path, base_commit: &str, options: &[&str]) -> Result<Printed, Error> {
    git(repo, ["--literal-pathspecs", "-c", "core.quotePath=false"])
        .args(PATCH_SETTINGS)
        .args(["diff-tree"])
        .args(PATCH_OPTIONS)
        .args(options)
        .attributes_from(base_commit)
        .stream(LIMIT as u64, CUT)
}

#[cfg(test)]
mod tests;
