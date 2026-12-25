//! Putting back the tracked files that a setup changed before it failed.
//!
//! A setup that runs again works in a worktree with a commit to check. What it changed and did not
//! finish would be taken for a change of the task: a recheck would refuse the worktree, and a
//! retry would commit it as the work of the agent. Only a file that was as in the commit before
//! the setup is put back, so nothing that an agent or a person did is lost.

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::path::Path;

use crate::Error;
use crate::error::describe;
use crate::git::{git, listed};

/// How many paths one call of Git gets. The system limits the length of a command.
const PATHS_PER_CALL: usize = 500;

/// How many files an error names.
const MAX_NAMED: usize = 10;

/// The tracked files of a worktree that differ from its commit before a setup runs.
#[derive(Debug)]
pub(super) struct Before(BTreeSet<String>);

impl Before {
    pub(super) fn look(worktree: &Path) -> Result<Self, Error> {
        let changes = changes(worktree)?.into_iter();
        Ok(Self(changes.map(|(_, path)| path).collect()))
    }

    /// Puts back what has changed in `worktree` since then, except in the files that differed
    /// already, and returns the paths. A file that was added to the index stays, because the
    /// commit has nothing to put in its place.
    ///
    /// # Errors
    ///
    /// Fails if a file still differs afterwards, and names it.
    pub(super) fn put_back(&self, worktree: &Path) -> Result<Vec<String>, Error> {
        let changed = self.changed_since(worktree)?;
        let mut failure = None;
        for paths in changed.chunks(PATHS_PER_CALL) {
            // It replaces a link in the path of a file and does not follow it.
            let checkout = git(worktree, ["checkout", "--quiet", "HEAD", "--"]).args(paths);
            let put_back = checkout.env("GIT_LITERAL_PATHSPECS", "1").run();
            failure = failure.or(put_back.err());
        }
        // Also without a failure, because Git leaves the commit of a submodule as it is.
        let left = match self.changed_since(worktree) {
            Ok(left) if left.is_empty() => return Ok(changed),
            Ok(left) => left,
            Err(error) => {
                failure = failure.or(Some(error));
                changed
            }
        };
        let mut named = listed(&left[..left.len().min(MAX_NAMED)]).replace('\n', ", ");
        if left.len() > MAX_NAMED {
            let _ = write!(named, ", and {} more", left.len() - MAX_NAMED);
        }
        let why = failure.map_or_else(String::new, |error| format!(": {}", describe(&error)));
        Err(Error::other(format!(
            "the setup changed files that Git tracks, and they could not be put back: {named}{why}"
        )))
    }

    fn changed_since(&self, worktree: &Path) -> Result<Vec<String>, Error> {
        let changes = changes(worktree)?.into_iter();
        let in_commit = changes.filter(|(is_new, _)| !is_new);
        let paths = in_commit.map(|(_, path)| path);
        Ok(paths.filter(|path| !self.0.contains(path)).collect())
    }
}

/// The files that differ from the commit that is checked out, in the index or in `worktree`, and
/// whether each is not in the commit. Untracked files are left out.
fn changes(worktree: &Path) -> Result<Vec<(bool, String)>, Error> {
    let args = [
        "status",
        "--porcelain",
        "-z",
        "--untracked-files=no",
        // What a setup builds in a submodule is no change of a file here.
        "--ignore-submodules=dirty",
        "--no-renames",
    ];
    let entries = git(worktree, args).entries()?.into_iter();
    // Two letters for the index and the worktree, and a space.
    let split = entries.filter_map(|entry| {
        let (state, path) = entry.split_at_checked(3)?;
        Some((state.starts_with('A'), path.to_owned()))
    });
    Ok(split.collect())
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::{PermissionsExt as _, symlink};

    use nook_test_support::{TempHome, TestRepo};

    use super::*;

    fn repo(home: &TempHome) -> TestRepo {
        let repo = TestRepo::init(home.path().join("repo"));
        for path in ["clean", "edited", "staged", "gone", "run", "src/file", "*"] {
            repo.write(path, "x\n");
        }
        repo.commit("initial commit");
        repo
    }

    #[test]
    fn only_what_was_as_in_the_commit_before_is_put_back() {
        let home = TempHome::new();
        let repo = repo(&home);
        let read = |path: &str| fs::read_to_string(repo.path().join(path)).unwrap();
        repo.write("edited", "of the agent\n");
        // The file itself is as in the commit, but what is in the index is not.
        repo.write("staged", "of the agent\n");
        repo.git(&["add", "staged"]);
        repo.write("staged", "x\n");
        let before = Before::look(repo.path()).unwrap();

        for path in ["clean", "edited", "staged", "*", "new", "added"] {
            repo.write(path, "of the setup\n");
        }
        repo.git(&["add", "clean", "added"]);
        fs::remove_file(repo.path().join("gone")).unwrap();
        let executable = fs::Permissions::from_mode(0o755);
        fs::set_permissions(repo.path().join("run"), executable).unwrap();
        let put_back = before.put_back(repo.path()).unwrap();

        assert_eq!(put_back, ["*", "clean", "gone", "run"]);
        for path in ["*", "clean", "gone", "run"] {
            assert_eq!(read(path), "x\n", "{path}");
        }
        for path in ["edited", "staged", "new", "added"] {
            assert_eq!(read(path), "of the setup\n", "{path}");
        }
        assert_eq!(repo.git(&["show", ":staged"]), "of the agent");
        let left = repo.git(&["status", "--porcelain"]);
        assert_eq!(left, "A  added\n M edited\nMM staged\n?? new");
        assert_eq!(
            before.put_back(repo.path()).unwrap(),
            Vec::<String>::new(),
            "nothing is left to put back"
        );
    }

    #[test]
    fn a_link_in_place_of_a_directory_is_replaced_and_not_followed() {
        let home = TempHome::new();
        let repo = repo(&home);
        let before = Before::look(repo.path()).unwrap();
        let outside = home.path().join("outside");
        fs::create_dir(&outside).unwrap();
        fs::write(outside.join("file"), "mine\n").unwrap();
        fs::remove_dir_all(repo.path().join("src")).unwrap();
        symlink(&outside, repo.path().join("src")).unwrap();

        before.put_back(repo.path()).unwrap();

        assert_eq!(fs::read_to_string(outside.join("file")).unwrap(), "mine\n");
        let file = repo.path().join("src/file");
        assert_eq!(fs::read_to_string(file).unwrap(), "x\n");
        assert!(!repo.path().join("src").is_symlink());
    }

    #[test]
    fn the_error_names_the_files_that_could_not_be_put_back() {
        let home = TempHome::new();
        let repo = TestRepo::init(home.path().join("repo"));
        let names: Vec<String> = (10..22).map(|number| format!("file-{number}")).collect();
        for name in &names {
            repo.write(name, "x\n");
        }
        repo.commit("initial commit");
        let before = Before::look(repo.path()).unwrap();
        // Another Git works in the worktree, or was killed there.
        repo.write(".git/index.lock", "");
        let change = |names: &[String]| {
            for name in names {
                repo.write(name, "of the setup\n");
            }
            before.put_back(repo.path()).unwrap_err().to_string()
        };

        let says = "the setup changed files that Git tracks, and they could not be put back: ";
        let one = change(&names[..1]);
        assert!(one.starts_with(&format!("{says}file-10: git ")), "{one}");
        assert!(one.contains("index.lock"), "{one}");
        let ten = change(&names[..10]);
        assert!(ten.contains(", file-19: git "), "{ten}");
        let all = change(&names);
        assert!(all.contains(", file-19, and 2 more: git "), "{all}");
        assert!(!all.contains("file-20,"), "{all}");
    }
}
