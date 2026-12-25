//! The diff that the gates get as `NOOK_DIFF` when an agent is about to end.
//!
//! It is made like the one for the checks, against the same commit and without what the commit
//! would leave out, but of the files as they are then. Nothing is committed for it: the agent goes
//! on afterwards, so its index, its branch, and the objects of the repository stay as they are.

use std::path::PathBuf;
use std::sync::Arc;

use crate::Error;
use crate::commit::{Comparison, write_diff};
use crate::config;
use crate::private;
use crate::refs::GitSettings;
use crate::task_git::{TaskGit, remove_dir};

/// What the diff is made from.
#[derive(Debug)]
pub(crate) struct Source<'a> {
    /// Git in the worktree, opened before the agent started.
    pub(crate) git: &'a Arc<TaskGit>,
    /// The Git settings from then.
    pub(crate) settings: &'a Arc<GitSettings>,
    /// The commit that the task branch started at.
    pub(crate) base_commit: &'a str,
    /// What the worktree was prepared with.
    pub(crate) config: &'a config::Worktree,
    /// Where to make it, from [`NookDir::during`](crate::paths::NookDir::during).
    pub(crate) dir: PathBuf,
}

/// The directory with the diff. Deleted on drop.
#[derive(Debug)]
pub(super) struct Diff(PathBuf);

impl Diff {
    /// Creates the new directory `dir`, in which there is no diff yet.
    pub(super) fn create(dir: PathBuf) -> Result<Self, Error> {
        // Left by a crash.
        remove_dir(&dir)?;
        private::create_dir(&dir)
            .map_err(|error| Error::failed("could not create the directory of the diff", error))?;
        Ok(Self(dir))
    }

    /// Makes the diff. This blocks. Git can run a filter that the settings name, so they have to be
    /// compared before.
    pub(super) fn make(&self, git: &TaskGit, compared: &Comparison) -> Result<(), Error> {
        let mut git = git.with_index(self.0.join("index"))?;
        let files = git.keep_files(self.0.join("objects"), &compared.left_out)?;
        let (_, start) = compared.start(&git)?;
        write_diff(&git, &start, &files, &self.path())
    }

    /// The file.
    pub(super) fn path(&self) -> PathBuf {
        self.0.join("task.diff")
    }
}

impl Drop for Diff {
    fn drop(&mut self) {
        if let Err(error) = remove_dir(&self.0) {
            tracing::warn!(%error, "could not delete the diff for the gates before an end");
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::time::Duration;

    use nook_test_support::{TempHome, TestRepo};

    use super::Diff;
    use crate::commit::Comparison;
    use crate::config;
    use crate::store::fixture::{Fixture, created};
    use crate::task_git::TaskGit;

    #[test]
    fn the_diff_has_all_work_since_the_base_commit_and_changes_nothing() {
        let (fixture, home) = (Fixture::new(), TempHome::new());
        let repo = TestRepo::init(home.path().join("repo"));
        repo.write(".gitignore", "ignored\n").write("edited", "a\n");
        let base = repo.write("untouched", "a\n").commit("initial commit");
        repo.write("committed", "x\n").commit("by the agent");
        repo.write("staged", "x\n").git(&["add", "staged"]);
        repo.write("edited", "b\n").write("new", "x\n");
        repo.write("ignored", "x\n").write("copied", "x\n");

        let config = config::Worktree {
            base: None,
            setup: None,
            setup_timeout: Duration::from_mins(1),
            copy: vec!["copied".into()],
            shared: Vec::new(),
        };
        let mut store = fixture.open();
        let id = store.create_task(|_| created("nook/1")).unwrap().id;
        let compared = Comparison::read(&store, id, &base, &config).unwrap();
        let git = TaskGit::open(repo.path(), home.path().join("index")).unwrap();
        let dir = home.path().join("during");
        // Left by a crash.
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("left"), "").unwrap();
        let before = || {
            let index = fs::read(repo.path().join(".git/index")).unwrap();
            let objects = repo.git(&["count-objects", "-v"]);
            (index, objects, repo.head())
        };
        let was = before();

        let diff = Diff::create(dir.clone()).unwrap();
        diff.make(&git, &compared).unwrap();

        assert_eq!(before(), was);
        assert!(!dir.join("left").exists());
        let path = diff.path();
        let files = repo.git(&["apply", "--numstat", path.to_str().unwrap()]);
        let expected = "1\t0\tcommitted\n1\t1\tedited\n1\t0\tnew\n1\t0\tstaged";
        assert_eq!(files, expected);
        drop(diff);
        assert!(!dir.exists());
    }
}
