//! The commits that only the Git directory of a worktree names, which goes with it.
//!
//! The objects of a commit are in the repository, but Git deletes them some time after nothing
//! names the commit anymore. A commit that somebody made on a detached `HEAD` is on no branch: only
//! the reflog of that `HEAD` has it, or a ref of the worktree itself. What the branch of the task
//! had once is in the reflog of the branch, which stays.
//!
//! Git also notes commits in files of that directory, which are in no ref and no reflog, and which
//! `git status` does not show:
//!
//! | File | Does it count? |
//! |---|---|
//! | `MERGE_AUTOSTASH`, `rebase-merge/autostash`, `rebase-apply/autostash` | [Yes](put_aside). It is what was not committed before `git merge --autostash` or `git rebase --autostash`, and nothing else has it until that ends |
//! | `ORIG_HEAD` | Yes. It is where `HEAD` was before a merge, a rebase, or a reset, also if there is no reflog |
//! | `MERGE_HEAD`, `CHERRY_PICK_HEAD`, `REVERT_HEAD`, `REBASE_HEAD`, `BISECT_HEAD`, and all else in `rebase-merge`, `rebase-apply`, and `sequencer` | Not by itself. Something [is not finished](unfinished) then, and only a person knows what is to become of it |
//! | `FETCH_HEAD` | No. Another repository has it |
//! | `AUTO_MERGE` | No. It is a tree that Git made from two commits |

use std::collections::BTreeSet;
use std::fs;
use std::io::ErrorKind;
use std::path::Path;

use super::submodules::{ensure_readable, git_of};
use crate::Error;
use crate::git::{Git, git};
use crate::task_git::{file_error, read_if_exists};

/// The refs that each worktree has for itself.
const OWN_REFS: [&str; 3] = ["refs/worktree", "refs/bisect", "refs/rewritten"];

/// Where Git notes what it put aside, until it brings that back.
const PUT_ASIDE: [&str; 3] = [
    "MERGE_AUTOSTASH",
    "rebase-merge/autostash",
    "rebase-apply/autostash",
];

/// What is there only while something is not finished, with what that is.
const UNFINISHED: [(&str, &str); 7] = [
    ("MERGE_HEAD", "merge"),
    ("rebase-merge", "rebase"),
    ("rebase-apply", "rebase or git am"),
    ("CHERRY_PICK_HEAD", "cherry-pick"),
    ("REVERT_HEAD", "revert"),
    ("sequencer", "cherry-pick or revert"),
    ("BISECT_LOG", "bisect"),
];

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
    named.extend(noted(git_dir, common_dir)?);
    let stay = once_at(in_worktree, &format!("refs/heads/{branch}"))?;

    // Without what is checked out in the worktrees, because this one goes.
    let lost = ["rev-list", MAX_NAMED];
    let lost = git(common_dir, lost).env("GIT_DIR", common_dir).args(named);
    let lost = lost.args(["--not", "--single-worktree", "--all"]);
    let lost = lost.args(stay).text()?;
    Ok(lost.lines().map(str::to_owned).collect())
}

/// The commits that files of `git_dir` name besides the refs, as far as the repository `common_dir`
/// still has them: what was [put aside](put_aside), and `ORIG_HEAD`.
///
/// # Errors
///
/// Fails if nobody can tell.
pub(super) fn noted(git_dir: &Path, common_dir: &Path) -> Result<BTreeSet<String>, Error> {
    let mut noted = BTreeSet::new();
    for name in PUT_ASIDE.iter().chain(&["ORIG_HEAD"]) {
        noted.extend(noted_as(name, git_dir, common_dir)?);
    }
    Ok(noted)
}

/// The commit with the changes that Git put aside in the worktree of `git_dir`, if no ref of the
/// repository `common_dir` leads to it.
///
/// # Errors
///
/// Fails if nobody can tell.
pub(super) fn put_aside(git_dir: &Path, common_dir: &Path) -> Result<Option<String>, Error> {
    for name in PUT_ASIDE {
        let Some(commit) = noted_as(name, git_dir, common_dir)? else {
            continue;
        };
        let newest = ["rev-list", "--max-count=1", &commit, "--not"];
        let newest = git(common_dir, newest).env("GIT_DIR", common_dir);
        let lost = newest.args(["--single-worktree", "--all"]).line()?;
        if lost.is_some() {
            return Ok(lost);
        }
    }
    Ok(None)
}

/// The commit that `name` in `git_dir` has, if the repository `common_dir` still has it.
fn noted_as(name: &str, git_dir: &Path, common_dir: &Path) -> Result<Option<String>, Error> {
    let file = git_dir.join(name);
    let commit = match read_if_exists(&file)? {
        Some(content) => {
            let commit = String::from_utf8_lossy(content.trim_ascii()).into_owned();
            if commit.is_empty() || !commit.bytes().all(|byte| byte.is_ascii_hexdigit()) {
                let why = format!("{} does not name a commit", file.display());
                return Err(Error::other(why));
            }
            // Git takes an object that it cannot read for one that is gone.
            let (dir, rest) = commit.split_at(commit.len().min(2));
            read_if_exists(&common_dir.join("objects").join(dir).join(rest))?;
            commit
        }
        // In the other format, no ref is a file.
        None => name.to_owned(),
    };
    let commit = format!("{commit}^{{commit}}");
    git_of(git_dir, &["rev-parse", "--verify", "--quiet", &commit]).line()
}

/// What Git has begun in the worktree of `git_dir` and not finished, such as a merge.
///
/// # Errors
///
/// Fails if nobody can tell.
pub(super) fn unfinished(git_dir: &Path) -> Result<Option<&'static str>, Error> {
    for (name, what) in UNFINISHED {
        let path = git_dir.join(name);
        let is_there = match fs::symlink_metadata(&path) {
            Ok(_) => true,
            Err(error) if error.kind() == ErrorKind::NotFound => {
                // In the other format, no ref is a file.
                let find = ["rev-parse", "--verify", "--quiet", name];
                name.ends_with("_HEAD") && git_of(git_dir, &find).succeeds()?
            }
            Err(error) => return Err(file_error(&path, &error)),
        };
        if is_there {
            return Ok(Some(what));
        }
    }
    Ok(None)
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
    use std::os::unix::fs::symlink;
    use std::path::PathBuf;
    use std::process::Command;

    use nook_test_support::{TempHome, TestRepo, git, isolate_git};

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

    /// Runs Git, which stops at a conflict or the like.
    fn stops(fixture: &Fixture, args: &[&str]) {
        let mut git = Command::new("git");
        let git = isolate_git(&mut git).arg("-C").arg(&fixture.worktree);
        let output = crate::spawn::output(git.args(args)).unwrap();
        assert!(!output.status.success(), "{args:?}");
    }

    /// Leaves the worktree on `task`, which has another `file` than the branch `theirs`, and with
    /// an `other` that is not committed.
    fn with_conflict() -> Fixture {
        let fixture = Fixture::new();
        fixture.git(&["checkout", "-q", "-b", "theirs"]);
        for (branch, content) in [("theirs", "theirs\n"), ("task", "ours\n")] {
            fixture.git(&["checkout", "-q", branch]);
            fs::write(fixture.worktree.join("file"), content).unwrap();
            fs::write(fixture.worktree.join("other"), "x\n").unwrap();
            fixture.git(&["add", "--all"]);
            fixture.commit(branch);
        }
        fs::write(fixture.worktree.join("other"), "mine\n").unwrap();
        fixture
    }

    #[test]
    fn what_git_put_aside_is_lost_until_a_ref_has_it() {
        let commands: [(&str, &[&str]); 3] = [
            ("MERGE_AUTOSTASH", &["merge", "-q", "--autostash", "theirs"]),
            (
                "rebase-merge/autostash",
                &["rebase", "-q", "--autostash", "theirs"],
            ),
            (
                "rebase-apply/autostash",
                &["rebase", "-q", "--apply", "--autostash", "theirs"],
            ),
        ];
        for (file, command) in commands {
            let fixture = with_conflict();
            let [git_dir, common_dir] = fixture.dirs();
            assert_eq!(put_aside(&git_dir, &common_dir).unwrap(), None);
            stops(&fixture, command);
            let commit = fs::read_to_string(git_dir.join(file)).unwrap();
            let commit = commit.trim();
            assert_eq!(fixture.git(&["show", &format!("{commit}:other")]), "mine");
            let aside = put_aside(&git_dir, &common_dir).unwrap();
            assert_eq!(aside.as_deref(), Some(commit), "{file}");
            let lost = fixture.look().unwrap();
            assert!(lost.iter().any(|lost| lost == commit), "{file}: {lost:?}");

            fixture.git(&["branch", "kept", commit]);
            assert_eq!(put_aside(&git_dir, &common_dir).unwrap(), None);
            assert_eq!(fixture.look().unwrap(), Vec::<String>::new(), "{file}");
        }
    }

    #[test]
    fn the_commit_before_a_reset_counts_also_without_a_reflog() {
        let fixture = Fixture::new();
        fixture.git(&["checkout", "-q", "--detach"]);
        let commit = fixture.commit("mine");
        fixture.git(&["reset", "-q", "--hard", "HEAD~"]);
        fs::remove_dir_all(fixture.dirs()[0].join("logs")).unwrap();
        assert_eq!(fixture.look().unwrap(), [&*commit]);
        // It is no change that Git put aside.
        let [git_dir, common_dir] = fixture.dirs();
        assert_eq!(put_aside(&git_dir, &common_dir).unwrap(), None);

        let (dir, file) = commit.split_at(2);
        fs::remove_file(common_dir.join("objects").join(dir).join(file)).unwrap();
        assert_eq!(fixture.look().unwrap(), Vec::<String>::new());
    }

    #[test]
    fn a_commit_that_another_repository_has_and_a_tree_do_not_count() {
        let fixture = Fixture::new();
        let commit = fixture.git(&["commit-tree", "HEAD^{tree}", "-m", "theirs"]);
        let tree = fixture.git(&["rev-parse", "HEAD^{tree}"]);
        let [git_dir, _] = fixture.dirs();
        fs::write(git_dir.join("FETCH_HEAD"), format!("{commit}\t\tx\n")).unwrap();
        fs::write(git_dir.join("AUTO_MERGE"), format!("{tree}\n")).unwrap();
        assert_eq!(fixture.look().unwrap(), Vec::<String>::new());
        assert_eq!(unfinished(&git_dir).unwrap(), None);
    }

    #[test]
    fn a_note_of_git_that_cannot_be_read_is_an_error() {
        let fixture = Fixture::new();
        fixture.git(&["checkout", "-q", "--detach"]);
        let commit = fixture.commit("mine");
        fixture.git(&["checkout", "-q", "task"]);
        let [git_dir, common_dir] = fixture.dirs();
        let note = git_dir.join("MERGE_AUTOSTASH");
        for content in ["", "ref: refs/heads/task\n"] {
            fs::write(&note, content).unwrap();
            let error = put_aside(&git_dir, &common_dir).unwrap_err().to_string();
            assert!(error.contains("does not name a commit"), "{error}");
        }

        fs::write(&note, format!("{commit}\n")).unwrap();
        let (dir, file) = commit.split_at(2);
        for file in [common_dir.join("objects").join(dir).join(file), note] {
            fs::remove_file(&file).unwrap();
            symlink(file.file_name().unwrap(), &file).unwrap();
            let error = put_aside(&git_dir, &common_dir).unwrap_err().to_string();
            assert!(error.contains("could not use "), "{error}");
        }
    }

    #[test]
    fn what_is_not_finished_is_named_until_it_ends() {
        type Case = (
            &'static str,
            &'static [&'static str],
            &'static [&'static str],
        );
        let cases: [Case; 6] = [
            ("merge", &["merge", "-q", "theirs"], &["merge", "--abort"]),
            (
                "rebase",
                &["rebase", "-q", "theirs"],
                &["rebase", "--abort"],
            ),
            (
                "rebase or git am",
                &["rebase", "-q", "--apply", "theirs"],
                &["rebase", "--abort"],
            ),
            (
                "cherry-pick",
                &["cherry-pick", "theirs"],
                &["cherry-pick", "--abort"],
            ),
            (
                "revert",
                &["revert", "--no-edit", "theirs"],
                &["revert", "--abort"],
            ),
            ("bisect", &["bisect", "start"], &["bisect", "reset"]),
        ];
        for (what, begin, end) in cases {
            let fixture = with_conflict();
            fixture.git(&["checkout", "-q", "--", "other"]);
            let [git_dir, _] = fixture.dirs();
            assert_eq!(unfinished(&git_dir).unwrap(), None);
            if what == "bisect" {
                fixture.git(begin);
            } else {
                stops(&fixture, begin);
            }
            assert_eq!(unfinished(&git_dir).unwrap(), Some(what));
            fixture.git(end);
            assert_eq!(unfinished(&git_dir).unwrap(), None, "{what}");
        }

        // The first of several is committed by hand, so only the list of the others is left.
        let fixture = Fixture::new();
        let [git_dir, _] = fixture.dirs();
        fs::create_dir(git_dir.join("sequencer")).unwrap();
        let what = unfinished(&git_dir).unwrap();
        assert_eq!(what, Some("cherry-pick or revert"));
        // A link to itself is there, and what cannot be looked up is not absent.
        symlink("BISECT_LOG", git_dir.join("BISECT_LOG")).unwrap();
        fs::remove_dir(git_dir.join("sequencer")).unwrap();
        assert_eq!(unfinished(&git_dir).unwrap(), Some("bisect"));
        symlink("loop", git_dir.join("loop")).unwrap();
        assert!(unfinished(&git_dir.join("loop")).is_err());
    }

    /// In this format, no ref is a file. Git has it since 2.45, so an older one has nothing to test.
    #[test]
    fn what_a_repository_with_reftable_notes_counts_too() {
        let home = TempHome::new();
        let place = home.path().join("reftable");
        let mut init = Command::new("git");
        let init = isolate_git(&mut init).args(["init", "-q", "--ref-format=reftable"]);
        let made = crate::spawn::output(init.arg(&place)).unwrap();
        if !made.status.success() {
            return;
        }
        let git_dir = place.join(".git");
        for config in [["user.name", "x"], ["user.email", "x@example.com"]] {
            git(&place, &[&["config"], &config[..]].concat());
        }
        git(&place, &["commit", "-q", "--allow-empty", "-m", "one"]);
        assert_eq!(unfinished(&git_dir).unwrap(), None);
        assert!(noted(&git_dir, &git_dir).unwrap().is_empty());

        let made = ["commit-tree", "HEAD^{tree}", "-m", "mine"];
        let commit = git(&place, &made);
        for name in ["MERGE_AUTOSTASH", "ORIG_HEAD"] {
            git(&place, &["update-ref", name, &commit]);
            assert!(!git_dir.join(name).exists());
            let noted = noted(&git_dir, &git_dir).unwrap();
            assert_eq!(noted.into_iter().collect::<Vec<_>>(), [&*commit], "{name}");
            git(&place, &["update-ref", "-d", name]);
        }
        git(&place, &["update-ref", "CHERRY_PICK_HEAD", &commit]);
        assert_eq!(unfinished(&git_dir).unwrap(), Some("cherry-pick"));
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
