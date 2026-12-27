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

/// Such as after a full disk. `git merge --quit` leaves the file there, so only a person who looks
/// at it can say that it may go.
#[test]
fn a_damaged_note_of_git_is_for_a_person_who_hears_how_to_find_the_commit() {
    for name in [
        "MERGE_AUTOSTASH",
        "rebase-merge/autostash",
        "rebase-apply/autostash",
        "ORIG_HEAD",
    ] {
        let fixture = with_conflict();
        let [git_dir, common_dir] = fixture.dirs();
        stops(&fixture, &["merge", "-q", "--autostash", "theirs"]);
        let note = git_dir.join("MERGE_AUTOSTASH");
        let lost = fs::read_to_string(&note).unwrap();
        let lost = lost.trim();
        fs::remove_file(note).unwrap();
        fixture.git(&["reset", "-q", "--hard"]);
        let _ = fs::remove_file(git_dir.join("ORIG_HEAD"));
        assert_eq!(fixture.look().unwrap(), Vec::<String>::new());

        let file = git_dir.join(name);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        let nothing = "\0".repeat(lost.len());
        let longer = format!("{lost}0");
        for content in [
            "",
            "\n",
            &nothing,
            &lost[..10],
            &longer,
            "ref: refs/heads/task\n",
        ] {
            fs::write(&file, content).unwrap();
            let mut errors = vec![fixture.look().unwrap_err()];
            // That one is no change that Git put aside.
            if name == "ORIG_HEAD" {
                assert_eq!(put_aside(&git_dir, &common_dir).unwrap(), None);
            } else {
                errors.push(put_aside(&git_dir, &common_dir).unwrap_err());
            }
            for error in errors {
                assert!(matches!(error, Error::Refused { .. }), "{content:?}");
                let error = error.to_string();
                let path = file.display();
                let begin = format!("the file {path} is empty or damaged, and it can be all that ");
                assert!(error.starts_with(&begin), "{error}");
                assert!(error.contains("look for that with git fsck"), "{error}");
            }
        }

        // What it says helps.
        let found = fixture.git(&["fsck"]);
        let dangling = format!("dangling commit {lost}");
        assert!(found.contains(&dangling), "{found}");
        assert_eq!(fixture.git(&["show", &format!("{lost}:other")]), "mine");
        fixture.git(&["branch", "kept", lost]);
        fs::remove_file(&file).unwrap();
        assert_eq!(fixture.look().unwrap(), Vec::<String>::new());
        assert_eq!(put_aside(&git_dir, &common_dir).unwrap(), None);
    }
}

/// The next try can read it.
#[test]
fn a_note_of_git_that_cannot_be_read_is_an_error() {
    let fixture = Fixture::new();
    fixture.git(&["checkout", "-q", "--detach"]);
    let commit = fixture.commit("mine");
    fixture.git(&["checkout", "-q", "task"]);
    let [git_dir, common_dir] = fixture.dirs();
    let note = git_dir.join("MERGE_AUTOSTASH");

    fs::write(&note, format!("{commit}\n")).unwrap();
    let (dir, file) = commit.split_at(2);
    for file in [common_dir.join("objects").join(dir).join(file), note] {
        fs::remove_file(&file).unwrap();
        symlink(file.file_name().unwrap(), &file).unwrap();
        let error = put_aside(&git_dir, &common_dir).unwrap_err();
        assert!(!matches!(error, Error::Refused { .. }), "{error}");
        let error = error.to_string();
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
