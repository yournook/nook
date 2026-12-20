//! The commits of a task and the patches of its files, for a client that shows
//! them to a person.
//!
//! Everything is read from the objects of the repository, by the hashes that were
//! recorded, so it is what was checked, also after the worktree is gone. For the
//! patch that the gates get, see [`commit::run`](crate::commit::run).

use std::path::Path;

use crate::Error;
use crate::git::{self, PATCH_OPTIONS};

/// The most bytes that are read of a patch. A longer one ends with [`CUT`].
pub const LIMIT: usize = 64 * 1024 * 1024;

/// The end of a patch that is over [`LIMIT`].
pub const CUT: &str = "\n[nook: the rest of this patch is not shown]\n";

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
#[derive(Debug, Clone, PartialEq, Eq)]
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
/// Returns [`Error::Git`] if git cannot be run or does not know a commit.
pub fn list(repo: &Path, base_commit: &str, commit: &str) -> Result<Vec<TaskCommit>, Error> {
    let output = git::run_git(
        repo,
        &[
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
    )?;
    Ok(output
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
/// Returns [`Error::Git`] if git cannot be run or does not know a commit.
pub fn commit_patch(repo: &Path, base_commit: &str, commit: &str) -> Result<Vec<u8>, Error> {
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
/// Returns [`Error::Git`] if git cannot be run or does not know a commit.
pub fn file_patch(
    repo: &Path,
    base_commit: &str,
    commit: &str,
    path: &str,
) -> Result<Vec<u8>, Error> {
    patch(repo, base_commit, &[base_commit, commit, "--", path])
}

fn patch(repo: &Path, base_commit: &str, options: &[&str]) -> Result<Vec<u8>, Error> {
    let mut args = vec![
        "--literal-pathspecs",
        "-c",
        "core.quotePath=false",
        "-c",
        "core.attributesFile=/dev/null",
        "-c",
        "diff.suppressBlankEmpty=false",
        "diff-tree",
    ];
    args.extend(PATCH_OPTIONS);
    args.extend(options);
    let mut command = git::command(repo);
    command.args(&args).env("GIT_ATTR_SOURCE", base_commit);
    let mut patch = git::bytes_up_to(LIMIT + 1, &args, command)?;
    if patch.len() > LIMIT {
        patch.truncate(LIMIT);
        patch.extend_from_slice(CUT.as_bytes());
    }
    Ok(patch)
}

#[cfg(test)]
mod tests {
    use nook_test_support::{TempHome, TestRepo};

    use super::{CUT, LIMIT, commit_patch, file_patch, list};

    fn repo(home: &TempHome) -> TestRepo {
        let repo = TestRepo::init(home.path().join("repo"));
        repo.git(&["config", "user.name", "Dev"]);
        repo.git(&["config", "user.email", "dev@example.com"]);
        repo
    }

    fn text(patch: Vec<u8>) -> String {
        String::from_utf8(patch).expect("the patch is UTF-8")
    }

    #[test]
    fn the_commits_are_those_of_the_task_and_a_merge_is_one() {
        let home = TempHome::new();
        let repo = repo(&home);
        repo.write("a.txt", "one\n");
        let base = repo.commit("base");
        repo.git(&["switch", "-q", "-c", "task"]);
        repo.write("a.txt", "one\ntwo\n");
        let first = repo.commit("first\n\n- with a body");
        repo.git(&["switch", "-q", "main"]);
        repo.write("main.txt", "main\n");
        repo.commit("on main");
        repo.git(&["switch", "-q", "task"]);
        repo.git(&["merge", "-q", "-m", "merge main", "main"]);
        let merge = repo.head();
        repo.write("c.txt", "three\n");
        let last = repo.commit("last");

        let commits = list(repo.path(), &base, &last).unwrap();

        let found: Vec<_> = commits
            .iter()
            .map(|commit| (&*commit.hash, &*commit.message))
            .collect();
        assert_eq!(
            found,
            [
                (&*first, "first\n\n- with a body"),
                (&*merge, "merge main"),
                (&*last, "last"),
            ]
        );
        let merged = text(commit_patch(repo.path(), &base, &merge).unwrap());
        assert!(merged.starts_with("1\t0\tmain.txt\n\n"), "{merged}");
        assert!(merged.contains("\n+main"), "{merged}");
        assert!(!merged.contains("a.txt"), "{merged}");
        assert_eq!(list(repo.path(), &base, &base).unwrap(), []);
    }

    #[test]
    fn a_patch_of_a_file_has_only_that_file_whatever_its_name_and_the_settings_say() {
        let home = TempHome::new();
        let repo = repo(&home);
        repo.write("[ab].txt", "one\n").write("a.txt", "one\n");
        repo.write("検索 1.txt", "one\n");
        let base = repo.commit("base");
        repo.git(&["config", "diff.noprefix", "true"]);
        repo.git(&["config", "diff.external", "false"]);
        // The agent says that its files are binary.
        repo.write(".gitattributes", "* -diff\n");
        repo.write("[ab].txt", "two\n").write("a.txt", "two\n");
        repo.write("検索 1.txt", "two\n");
        let commit = repo.commit("change");

        for path in ["[ab].txt", "検索 1.txt"] {
            let patch = text(file_patch(repo.path(), &base, &commit, path).unwrap());
            assert!(patch.contains("\n-one\n+two\n"), "{patch}");
            assert_eq!(patch.matches("diff --git").count(), 1, "{patch}");
            let header = format!("diff --git a/{path} b/{path}\n");
            assert!(patch.starts_with(&header), "{patch}");
        }
    }

    #[test]
    fn the_first_commit_of_a_history_of_its_own_is_shown_whole() {
        let home = TempHome::new();
        let repo = repo(&home);
        repo.write("a.txt", "one\n");
        let base = repo.commit("base");
        repo.git(&["switch", "-q", "--orphan", "other"]);
        repo.write("b.txt", "two\n");
        let root = repo.commit("a new start");

        let patch = text(commit_patch(repo.path(), &base, &root).unwrap());

        assert!(patch.contains("new file mode"), "{patch}");
        assert!(patch.contains("\n+two"), "{patch}");
    }

    #[test]
    fn a_patch_over_the_limit_is_cut_and_says_so() {
        let home = TempHome::new();
        let repo = repo(&home);
        repo.write("a.txt", "");
        let base = repo.commit("base");
        repo.write("a.txt", "x".repeat(LIMIT + 10));
        let commit = repo.commit("huge");

        let patch = file_patch(repo.path(), &base, &commit, "a.txt").unwrap();

        assert_eq!(patch.len(), LIMIT + CUT.len());
        assert!(patch.ends_with(CUT.as_bytes()));
    }

    #[test]
    fn an_unknown_commit_is_an_error() {
        let home = TempHome::new();
        let repo = repo(&home);
        repo.write("a.txt", "one\n");
        let base = repo.commit("base");
        let unknown = "0123456789012345678901234567890123456789";

        assert!(list(repo.path(), &base, unknown).is_err());
        assert!(commit_patch(repo.path(), &base, unknown).is_err());
        assert!(file_patch(repo.path(), &base, unknown, "a.txt").is_err());
    }
}
