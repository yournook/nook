//! What the repository has of a worktree in its Git directory, also if `git worktree list` does not
//! say so: Git leaves out an entry that it cannot read, without a word.

use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt as _;
use std::path::{Path, PathBuf};

use super::clean::canonical;
use super::submodules::dirs_in;
use crate::Error;
use crate::task_git::{dir_of, read_if_exists};

/// The Git directory of `worktree`, whose directory can be gone. `None` if the repository has none
/// for certain.
///
/// # Errors
///
/// Fails if git fails, or if an entry cannot be read, because it could be that of `worktree`.
pub(super) fn git_dir_of(repo: &Path, worktree: &Path) -> Result<Option<PathBuf>, Error> {
    let common_dir = dir_of(repo, "--git-common-dir")?;
    let pointer = canonical(worktree).join(".git");
    for git_dir in dirs_in(&common_dir.join("worktrees"))? {
        // Git does not know a worktree without this file either.
        let Some(written) = read_if_exists(&git_dir.join("gitdir"))? else {
            continue;
        };
        let written = git_dir.join(OsStr::from_bytes(written.trim_ascii_end()));
        if canonical(&written) == pointer {
            return Ok(Some(git_dir));
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::symlink;

    use nook_test_support::{TempHome, TestRepo};

    use super::*;
    use crate::worktree::clean::is_listed;

    #[test]
    fn a_worktree_is_unknown_only_if_every_entry_can_be_read() {
        let home = TempHome::new();
        let repo = TestRepo::init(home.path().join("repo"));
        repo.write("file", "x\n").commit("one");
        let [first, second, none] = ["a", "b", "none"].map(|name| home.path().join(name));
        let find = |worktree: &Path| git_dir_of(repo.path(), worktree);
        assert_eq!(find(&first).unwrap(), None);
        for worktree in [&first, &second] {
            let worktree = worktree.to_str().unwrap();
            repo.git(&["worktree", "add", "-q", "--detach", worktree]);
        }
        let entries = repo.path().join(".git/worktrees");
        let is_at = |worktree: &Path, name: &str| {
            let found = find(worktree).unwrap().unwrap();
            assert_eq!(canonical(&found), canonical(&entries.join(name)));
        };
        is_at(&first, "a");
        is_at(&second, "b");
        fs::remove_dir_all(&second).unwrap();
        is_at(&second, "b");
        assert_eq!(find(&none).unwrap(), None);

        // A link to itself cannot be read, also by root. Git leaves the entry out.
        let pointer = entries.join("b/gitdir");
        fs::remove_file(&pointer).unwrap();
        assert_eq!(find(&second).unwrap(), None);
        symlink("gitdir", &pointer).unwrap();
        for worktree in [&second, &none] {
            find(worktree).unwrap_err();
            is_listed(repo.path(), worktree).unwrap_err();
        }
        assert!(is_listed(repo.path(), &first).unwrap());
    }
}
