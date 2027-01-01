//! The commits and patches of a task, for a person. Everything is read by the hashes that were
//! recorded, so it is what was checked, also after the worktree is gone.

use std::path::Path;

use crate::Error;
use crate::repository::git::{PATCH_OPTIONS, PATCH_SETTINGS, Printed, git};

pub use nook_protocol::commits::*;

/// 64 MiB, the limit for a patch and for the messages of all commits of a task.
const LIMIT: usize = 67_108_864;

const CUT: &str = "\n[nook: the rest of this patch is not shown]\n";

/// The oldest commit is first. A merge counts as one, without those that it brought in.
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

/// A line `<added>\t<deleted>\t<path>` for each file, an empty line, and the patch. A binary file
/// has `-` for both counts. The attributes come from `base_commit`, so that the agent cannot hide
/// the lines of a file.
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
