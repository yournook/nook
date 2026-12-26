//! The commits that only the Git directory of a worktree names, which goes with it.
//!
//! The objects of a commit are in the repository, but Git deletes them some time after nothing
//! names the commit anymore. A commit that somebody made on a detached `HEAD` is on no branch: only
//! the reflog of that `HEAD` has it, or a ref of the worktree itself. What the branch of the task
//! had once is in the reflog of the branch, which stays.

use std::collections::BTreeSet;
use std::path::Path;

use super::submodules::ensure_readable;
use crate::Error;
use crate::git::{Git, git};
use crate::task_git::read_if_exists;

/// The refs that each worktree has for itself.
const OWN_REFS: [&str; 3] = ["refs/worktree", "refs/bisect", "refs/rewritten"];

/// How many commits an error names at most.
const MAX_NAMED: &str = "--max-count=10";

/// The newest commits that only `git_dir`, that of a worktree, names. Nothing else of the repository
/// `common_dir` leads to them, and neither did its `branch` at any time.
///
/// # Errors
///
/// Fails if git fails, and if a ref or a reflog cannot be read, which Git leaves out silently.
pub(super) fn only_in(
    git_dir: &Path,
    common_dir: &Path,
    branch: &str,
) -> Result<Vec<String>, Error> {
    // Where the refs and the reflogs are, in the one format or in the other.
    for names in ["logs", "refs", "reftable"] {
        ensure_readable(&git_dir.join(names))?;
    }
    read_if_exists(&common_dir.join("logs/refs/heads").join(branch))?;
    let in_worktree = |args: &[&str]| git(git_dir, args).env("GIT_DIR", git_dir);
    let mut named = lines(in_worktree(&["for-each-ref", "--format=%(objectname)"]).args(OWN_REFS))?;
    // It can be detached, and the repository can be set to keep no reflogs.
    named.extend(in_worktree(&["rev-parse", "--verify", "--quiet", "HEAD"]).line()?);
    named.extend(once_at(in_worktree, "HEAD")?);
    let stay = once_at(in_worktree, &format!("refs/heads/{branch}"))?;

    // Without what is checked out in the worktrees, because this one goes.
    let lost = ["rev-list", MAX_NAMED];
    let lost = git(common_dir, lost).env("GIT_DIR", common_dir).args(named);
    let lost = lost.args(["--not", "--single-worktree", "--all"]);
    let lost = lost.args(stay).text()?;
    Ok(lost.lines().map(str::to_owned).collect())
}

/// Each commit at which the ref `name` ever was, as far as its reflog says.
fn once_at(in_worktree: impl Fn(&[&str]) -> Git, name: &str) -> Result<BTreeSet<String>, Error> {
    if !in_worktree(&["reflog", "exists", name]).succeeds()? {
        return Ok(BTreeSet::new());
    }
    lines(in_worktree(&["rev-list", "--walk-reflogs", name]))
}

fn lines(git: Git) -> Result<BTreeSet<String>, Error> {
    Ok(git.text()?.lines().map(str::to_owned).collect())
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::symlink;
    use std::path::PathBuf;

    use nook_test_support::{TempHome, TestRepo, git};

    use super::*;

    struct Fixture {
        _home: TempHome,
        repo: TestRepo,
        worktree: PathBuf,
    }

    impl Fixture {
        /// A repository with a worktree on the branch `task`, which has a commit of its own.
        fn new() -> Self {
            let home = TempHome::new();
            let repo = TestRepo::init(home.path().join("repo"));
            repo.write("file", "x\n").commit("one");
            let worktree = home.path().join("worktree");
            let add = ["worktree", "add", "-q", "-b", "task"];
            repo.git(&[&add[..], &[worktree.to_str().unwrap()]].concat());
            let fixture = Self {
                _home: home,
                repo,
                worktree,
            };
            fixture.commit("of the task");
            fixture
        }

        fn git(&self, args: &[&str]) -> String {
            git(&self.worktree, args)
        }

        /// Two commits need two messages, because the tests commit at a fixed time.
        fn commit(&self, message: &str) -> String {
            self.git(&["commit", "-q", "--allow-empty", "-m", message]);
            self.git(&["rev-parse", "HEAD"])
        }

        fn dirs(&self) -> [PathBuf; 2] {
            let common = self.repo.path().join(".git");
            [common.join("worktrees/worktree"), common]
        }

        fn look(&self) -> Result<Vec<String>, Error> {
            let [git_dir, common_dir] = self.dirs();
            only_in(&git_dir, &common_dir, "task")
        }
    }

    #[test]
    fn a_commit_is_lost_if_only_a_detached_head_ever_had_it() {
        let fixture = Fixture::new();
        assert_eq!(fixture.look().unwrap(), Vec::<String>::new());
        // The reflog of the branch keeps this one.
        fixture.git(&["reset", "-q", "--hard", "HEAD~"]);
        assert_eq!(fixture.look().unwrap(), Vec::<String>::new());

        fixture.git(&["checkout", "-q", "--detach"]);
        let first = fixture.commit("first");
        let second = fixture.commit("second");
        for _ in 0..2 {
            assert_eq!(fixture.look().unwrap(), [&*second, &*first]);
            fixture.git(&["checkout", "-q", "task"]);
        }
        fixture.git(&["branch", "kept", &first]);
        assert_eq!(fixture.look().unwrap(), [&*second]);
        // Without its reflog, only what is checked out names it.
        fixture.git(&["checkout", "-q", "--detach", &second]);
        fs::remove_dir_all(fixture.dirs()[0].join("logs")).unwrap();
        assert_eq!(fixture.look().unwrap(), [&*second]);
        fixture.git(&["branch", "-f", "kept", &second]);
        assert_eq!(fixture.look().unwrap(), Vec::<String>::new());
    }

    /// Git deletes the objects before it shortens the reflog, or somebody did.
    #[test]
    fn a_commit_that_is_gone_already_is_not_lost_with_the_worktree() {
        let fixture = Fixture::new();
        fixture.git(&["checkout", "-q", "--detach"]);
        let commit = fixture.commit("mine");
        fixture.git(&["checkout", "-q", "task"]);
        assert_eq!(fixture.look().unwrap(), [&*commit]);
        let (dir, file) = commit.split_at(2);
        let objects = fixture.dirs()[1].join("objects");
        fs::remove_file(objects.join(dir).join(file)).unwrap();
        assert_eq!(fixture.look().unwrap(), Vec::<String>::new());
    }

    #[test]
    fn a_ref_of_the_worktree_itself_keeps_nothing() {
        for name in ["refs/worktree/mine", "refs/bisect/bad", "refs/rewritten/x"] {
            let fixture = Fixture::new();
            let made = ["commit-tree", "HEAD^{tree}", "-p", "HEAD", "-m", "mine"];
            let commit = fixture.git(&made);
            fixture.git(&["update-ref", name, &commit]);
            assert_eq!(fixture.look().unwrap(), [&*commit], "{name}");
        }
    }

    #[test]
    fn what_cannot_be_read_is_not_taken_for_nothing() {
        let fixture = Fixture::new();
        fixture.git(&["update-ref", "refs/worktree/mine", "HEAD"]);
        let [git_dir, common_dir] = fixture.dirs();
        // In the other format, everything is in there.
        fs::create_dir(git_dir.join("reftable")).unwrap();
        fs::write(git_dir.join("reftable/tables.list"), "").unwrap();
        for file in [
            git_dir.join("logs/HEAD"),
            git_dir.join("refs/worktree/mine"),
            git_dir.join("reftable/tables.list"),
            common_dir.join("logs/refs/heads/task"),
        ] {
            let content = fs::read(&file).unwrap();
            fs::remove_file(&file).unwrap();
            // A link to itself cannot be read, also by root.
            symlink(file.file_name().unwrap(), &file).unwrap();
            let error = fixture.look().unwrap_err().to_string();
            assert!(error.contains("could not use "), "{error}");
            fs::remove_file(&file).unwrap();
            fs::write(&file, content).unwrap();
            assert_eq!(fixture.look().unwrap(), Vec::<String>::new());
        }
    }
}
