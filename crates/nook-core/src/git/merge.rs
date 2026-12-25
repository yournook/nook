//! Merging two commits without a worktree.

use std::process::Output;

use super::{Git, PROTOCOLS};
use crate::Error;

/// Merges `theirs` into `ours` with `git merge-tree` and the `options`, and returns what it
/// printed. It makes objects only, and ends with status 1 if there is a conflict. `git` gives Git
/// in the repository.
///
/// If both moved a submodule, Git looks for the commits in the submodule. It would fetch one that
/// is missing there with a program that the settings of the submodule name, and an agent can write
/// those. So the merge fetches nothing. Such a submodule is in conflict.
///
/// # Errors
///
/// Fails if git cannot be run, if it does not know a commit, or if an object is missing.
pub(crate) fn merge_tree(
    git: impl Fn() -> Git,
    options: &[&str],
    [ours, theirs]: [&str; 2],
) -> Result<Output, Error> {
    let merge = || {
        let merge = git()
            .env(PROTOCOLS, "")
            .args(["merge-tree", "--write-tree"]);
        merge.args(options).args([ours, theirs])
    };
    // Git also ends with 1 if it does not know a commit, but it prints no tree then.
    let is_done =
        |output: &Output| matches!(output.status.code(), Some(0 | 1)) && !output.stdout.is_empty();
    let mut first = merge();
    let output = first.output()?;
    if is_done(&output) {
        return Ok(output);
    }
    // The repository itself can be a partial clone, in which files are missing until somebody
    // needs them. This reads all that changed, and never looks into a submodule.
    let read = ["diff-tree", "-r", "--numstat", "--no-ext-diff"];
    for sides in [[ours, theirs], [theirs, ours]] {
        let read = git().args(read).args(["--no-textconv", "--merge-base"]);
        if read.args(sides).run().is_err() {
            return Err(first.failure(&output));
        }
    }
    let mut again = merge();
    let output = again.output()?;
    if is_done(&output) {
        Ok(output)
    } else {
        Err(again.failure(&output))
    }
}

#[cfg(test)]
mod tests {
    use nook_test_support::{TempHome, TestRepo, git as git_in};

    use super::super::git;
    use super::*;

    #[test]
    fn a_partial_clone_gets_the_files_that_a_merge_needs() {
        let home = TempHome::new();
        let origin = TestRepo::init(home.path().join("origin"));
        let base = origin.write("file", "1\n2\n3\n4\n5\n").commit("base");
        let ours = origin.write("file", "one\n2\n3\n4\n5\n").commit("ours");
        origin.git(&["switch", "--quiet", "--create", "other", &base]);
        let theirs = origin.write("file", "1\n2\n3\n4\nfive\n").commit("theirs");
        for allowed in ["uploadpack.allowFilter", "uploadpack.allowAnySHA1InWant"] {
            origin.git(&["config", allowed, "true"]);
        }
        let url = format!("file://{}", origin.path().display());
        let clone = ["clone", "--quiet", "--bare", "--filter=blob:none", &url];
        git_in(home.path(), &[&clone[..], &["clone"]].concat());
        let clone = home.path().join("clone");
        let missing = ["rev-list", "--all", "--objects", "--missing=print"];
        let missing = git_in(&clone, &missing);
        assert_eq!(missing.matches('?').count(), 3, "{missing}");

        let merged = merge_tree(|| git(&clone, [""; 0]), &[], [&ours, &theirs]).unwrap();

        assert!(merged.status.success());
        let tree = String::from_utf8(merged.stdout).unwrap();
        let file = format!("{}:file", tree.trim());
        assert_eq!(git_in(&clone, &["show", &file]), "one\n2\n3\n4\nfive");
    }

    #[test]
    fn a_commit_that_is_not_there_is_an_error_that_names_it() {
        let home = TempHome::new();
        let repo = TestRepo::init(home.path().join("repo"));
        let head = repo.write("file", "x\n").commit("one");
        let missing = "c0de".repeat(10);
        let merged = merge_tree(|| git(repo.path(), [""; 0]), &[], [&head, &missing]);
        let error = merged.unwrap_err().to_string();
        assert!(error.contains("merge-tree"), "{error}");
        assert!(error.contains(&missing), "{error}");
    }
}
