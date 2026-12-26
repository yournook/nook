//! Giving a worktree that stays after its teardown the files back that it had before.
//!
//! Everything was committed when the teardown began. So a file that differs now was written by the
//! teardown, or by a person who worked there meanwhile, and nobody can tell which. It is moved
//! away and not deleted.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use super::{TaskGit, differing, file_error, remove};
use crate::Error;
use crate::git::Git;
use crate::prepared::made::is_below;
use crate::private;

/// How many files one call of Git writes. The system limits the length of its arguments.
const AT_ONCE: usize = 500;

impl TaskGit {
    /// Writes the files again that the commits have that are checked out in the worktree and in
    /// its `submodules`. What is in their place, and what is new and not ignored, is moved to the
    /// directory `aside`, at the path that it had. That directory is only made if there is
    /// something. What is at or below the paths `kept` stays, and so does a commit that somebody
    /// checked out in a submodule.
    ///
    /// # Errors
    ///
    /// Fails if git fails, or if a file cannot be moved. Nothing is deleted then either.
    pub(crate) fn put_back(
        &self,
        submodules: &[PathBuf],
        kept: &HashSet<PathBuf>,
        aside: &Path,
    ) -> Result<(), Error> {
        self.read("HEAD")?;
        let git = |args: &[&str]| self.git(args).attributes_from("HEAD");
        self.put_back_in(Path::new(""), git, kept, aside)?;
        for path in submodules {
            // The teardown can have deleted it.
            if fs::symlink_metadata(self.worktree.join(path).join(".git")).is_ok() {
                self.put_back_in_submodule(path, kept, aside)?;
            }
        }
        // As after `git rm`. If something else is staged, only that index may have it.
        let staged = ["diff-index", "--cached", "--name-only", "--diff-filter=d"];
        let staged = self.git_with_its_index(&staged);
        let staged = staged.args(["--ignore-submodules=none", "HEAD"]);
        if staged.bytes()?.is_empty() {
            self.publish_index()?;
        }
        Ok(())
    }

    fn put_back_in_submodule(
        &self,
        path: &Path,
        kept: &HashSet<PathBuf>,
        aside: &Path,
    ) -> Result<(), Error> {
        let Some(commit) = self.checked_out_in(path)? else {
            return Ok(());
        };
        let objects = self.place_in(path, "objects")?;
        let index = self.index.with_extension("submodule");
        let git = |args: &[&str]| {
            let git = self.git_in_submodule(path, &index, &objects, args);
            git.attributes_from(&commit)
        };
        remove(&index)?;
        let read = git(&["read-tree", &commit]).run();
        let done = read.and_then(|()| self.put_back_in(path, git, kept, aside));
        remove(&index)?;
        done
    }

    /// [Puts back](Self::put_back) what is in the directory `dir`, for which `git` has an index
    /// with the commit.
    fn put_back_in(
        &self,
        dir: &Path,
        git: impl Fn(&[&str]) -> Git,
        kept: &HashSet<PathBuf>,
        aside: &Path,
    ) -> Result<(), Error> {
        let found = differing(&git)?;
        let move_away = |file: &Path| {
            let from = self.worktree.join(file);
            let to = aside.join(file);
            private::create_parent(&to)
                .and_then(|()| fs::rename(&from, &to))
                .map_err(|error| file_error(&from, &error))
        };
        let mut gone = Vec::new();
        for file in &found.modified {
            match fs::symlink_metadata(self.worktree.join(dir).join(file)) {
                // A submodule in which somebody checked out another commit.
                Ok(there) if there.is_dir() => continue,
                Ok(_) => move_away(&dir.join(file))?,
                // Git writes no file if there is something after all.
                Err(_) => {}
            }
            gone.push(file);
        }
        for file in &found.untracked {
            let file = dir.join(file);
            if !is_below(kept, &file) {
                move_away(&file)?;
            }
        }
        for files in gone.chunks(AT_ONCE) {
            git(&["checkout-index", "--"]).args(files).run()?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;

    use super::super::fixture::{Fixture, SUBMODULES};
    use super::*;

    struct Changed {
        fixture: Fixture,
        aside: PathBuf,
    }

    impl Changed {
        fn new() -> Self {
            let fixture = Fixture::new();
            let aside = fixture.home.path().join("aside");
            Self { fixture, aside }
        }

        fn put_back(&self, kept: &[&str]) {
            let kept = kept.iter().map(PathBuf::from).collect();
            let submodules = SUBMODULES.map(PathBuf::from);
            let git = self.fixture.git();
            git.put_back(&submodules, &kept, &self.aside).unwrap();
        }

        fn read(&self, path: &str) -> Option<String> {
            fs::read_to_string(self.fixture.repo.path().join(path)).ok()
        }

        fn moved(&self, path: &str) -> Option<String> {
            fs::read_to_string(self.aside.join(path)).ok()
        }
    }

    #[test]
    fn a_worktree_and_its_submodules_get_their_files_back_and_nothing_that_was_written_is_lost() {
        let changed = Changed::new();
        let (fixture, repo) = (&changed.fixture, &changed.fixture.repo);
        changed.put_back(&[]);
        assert!(!changed.aside.exists());
        fixture.has_run();

        for (dir, code) in [("", "code"), ("sub/", "file"), ("sub/inner/", "file")] {
            let path = |name: &str| format!("{dir}{name}");
            let file = path(code);
            repo.delete(&file);
            changed.put_back(&[]);
            assert_eq!(changed.read(&file).as_deref(), Some("x\n"), "{file}");
            assert!(!changed.aside.exists(), "nothing was written");

            repo.write(&file, "changed\n")
                .write(path("new dir/new"), "new\n")
                .write(path("kept/one"), "kept\n");
            changed.put_back(&[&path("kept")]);
            assert_eq!(changed.read(&file).as_deref(), Some("x\n"), "{file}");
            assert_eq!(changed.moved(&file).as_deref(), Some("changed\n"));
            assert_eq!(changed.read(&path("new dir/new")), None);
            let new = changed.moved(&path("new dir/new"));
            assert_eq!(new.as_deref(), Some("new\n"));
            let kept = changed.read(&path("kept/one"));
            assert_eq!(kept.as_deref(), Some("kept\n"));
            repo.delete(path("kept/one"));
            assert_eq!(fixture.changes(), [""; 0]);
            fs::remove_dir_all(&changed.aside).unwrap();
        }
        assert!(!fixture.has_run(), "no program of a submodule runs");
    }

    #[test]
    fn a_link_is_moved_itself_and_an_ignored_file_stays() {
        let changed = Changed::new();
        let repo = &changed.fixture.repo;
        symlink("nowhere", repo.path().join("link")).unwrap();
        repo.write("sub/out/built", "x\n");

        changed.put_back(&[]);

        let link = fs::read_link(changed.aside.join("link")).unwrap();
        assert_eq!(link, Path::new("nowhere"));
        assert!(changed.read("sub/out/built").is_some());
    }

    #[test]
    fn a_commit_that_somebody_checked_out_in_a_submodule_stays_with_its_files() {
        let changed = Changed::new();
        let fixture = &changed.fixture;
        fixture.repo.write("sub/file", "theirs\n");
        fixture.in_dir("sub", &["add", "file"]);
        let commit = fixture.commit_in("sub");
        fixture.repo.delete("sub/file");

        changed.put_back(&[]);

        assert_eq!(fixture.in_dir("sub", &["rev-parse", "HEAD"]), commit);
        assert_eq!(changed.read("sub/file").as_deref(), Some("theirs\n"));
        assert!(!changed.aside.exists());
    }

    #[test]
    fn a_submodule_that_was_deleted_is_as_one_that_is_not_filled_in() {
        let changed = Changed::new();
        fs::remove_dir_all(changed.fixture.repo.path().join("sub")).unwrap();

        changed.put_back(&[]);

        assert_eq!(changed.fixture.changes(), [""; 0]);
    }

    /// Only the index has what is staged and was changed again since.
    #[test]
    fn what_was_only_staged_stays_staged_except_a_deletion() {
        let changed = Changed::new();
        let repo = &changed.fixture.repo;
        repo.git(&["rm", "--quiet", "code"]);
        changed.put_back(&[]);
        assert_eq!(changed.read("code").as_deref(), Some("x\n"));
        assert_eq!(changed.fixture.changes(), [""; 0]);

        repo.write("code", "staged\n").git(&["add", "code"]);
        repo.write("code", "changed again\n");
        changed.put_back(&[]);
        assert_eq!(repo.git(&["show", ":code"]), "staged");
        assert_eq!(changed.moved("code").as_deref(), Some("changed again\n"));
    }

    #[test]
    fn a_file_outside_a_sparse_checkout_is_not_written() {
        let changed = Changed::new();
        let repo = &changed.fixture.repo;
        repo.write("away/file", "x\n").commit("a directory");
        repo.git(&["sparse-checkout", "set", "--no-cone", "/*", "!/away/"]);
        assert_eq!(changed.read("away/file"), None);
        repo.delete("code");

        changed.put_back(&[]);

        assert_eq!(changed.read("away/file"), None);
        assert_eq!(changed.read("code").as_deref(), Some("x\n"));
    }
}
