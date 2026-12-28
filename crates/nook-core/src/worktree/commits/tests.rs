//! Which commits would be lost with a worktree, see
//! `docs/terminal-ui/closed-pull-requests.md#what-only-you-can-solve`.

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
        // Whoever keeps this one keeps the first one too.
        assert_eq!(fixture.look().unwrap(), [&*second]);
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
                let git = format!("git --git-dir='{}' --work-tree=.", common_dir.display());
                let says = format!(
                    "the file {path} is empty or damaged, so nobody can tell which commit Git \
                     noted in it; look at each dangling commit that {git} fsck --no-reflogs \
                     lists, with {git} show <commit>, keep what you need with {git} branch <name> \
                     <commit>, and then delete the file"
                );
                assert_eq!(error, says);
            }
        }

        // What it says helps.
        let git_in = |args: &str| {
            let command = format!("{} {args}", git_in(&common_dir));
            let mut shell = Command::new("/bin/sh");
            let shell = isolate_git(shell.args(["-c", &command]).current_dir("/"));
            let output = crate::spawn::output(shell).unwrap();
            assert!(output.status.success(), "{command}: {output:?}");
            String::from_utf8(output.stdout).unwrap()
        };
        let found = git_in("fsck --no-reflogs");
        let dangling = format!("dangling commit {lost}");
        assert!(found.contains(&dangling), "{found}");
        assert_eq!(git_in(&format!("show {lost}:other")), "mine\n");
        git_in(&format!("branch kept {lost}"));
        fs::remove_file(&file).unwrap();
        assert_eq!(fixture.look().unwrap(), Vec::<String>::new());
        assert_eq!(put_aside(&git_dir, &common_dir).unwrap(), None);
    }
}

/// After the file is deleted, a drop by a person does not look for the others.
#[test]
fn a_damaged_note_does_not_hide_the_commits_that_only_the_git_directory_names() {
    let fixture = Fixture::new();
    // The reflog of the branch keeps this one.
    let of_the_branch = fixture.commit("once on the branch");
    fixture.git(&["reset", "-q", "--hard", "HEAD~"]);
    let made = ["commit-tree", "HEAD^{tree}", "-m"];
    let [before, aside, own] =
        ["before", "aside", "own"].map(|it| fixture.git(&[&made[..], &[it]].concat()));
    fixture.git(&["update-ref", "refs/worktree/own", &own]);
    fixture.git(&["checkout", "-q", "--detach", &of_the_branch]);
    let left = fixture.commit("left");
    fixture.git(&["checkout", "-q", "task"]);
    // A reset does this, and then the reflog still names the commit.
    let [git_dir, common_dir] = fixture.dirs();
    let orig_head = git_dir.join("ORIG_HEAD");
    fs::write(git_dir.join("MERGE_AUTOSTASH"), format!("{aside}\n")).unwrap();

    let names = |error: Error, commits: &[&String]| {
        assert!(matches!(error, Error::Refused { .. }), "{error}");
        let error = error.to_string();
        let (_, rest) = error
            .split_once(" noted in it, and only the Git directory around it names ")
            .unwrap_or_else(|| panic!("{error}"));
        let (named, rest) = rest.split_once("; look at those and at each ").unwrap();
        let named: BTreeSet<_> = named.split(", ").collect();
        let commits = commits.iter().map(|commit| commit.as_str()).collect();
        assert_eq!(named, commits, "{error}");
        assert!(rest.ends_with("and then delete the file"), "{error}");
    };
    fs::write(&orig_head, "").unwrap();
    names(fixture.look().unwrap_err(), &[&aside, &own, &left]);
    assert_eq!(
        put_aside(&git_dir, &common_dir).unwrap(),
        Some(aside.clone())
    );

    fs::write(&orig_head, format!("{before}\n")).unwrap();
    let damaged = git_dir.join("rebase-apply/autostash");
    fs::create_dir(damaged.parent().unwrap()).unwrap();
    fs::write(damaged, "").unwrap();
    let all = [&before, &aside, &own, &left];
    names(fixture.look().unwrap_err(), &all);
    names(put_aside(&git_dir, &common_dir).unwrap_err(), &all);
    // It names them also if the other one is damaged as well.
    fs::write(&orig_head, "").unwrap();
    names(put_aside(&git_dir, &common_dir).unwrap_err(), &all[1..]);
}

/// The rest can be as many as somebody made.
#[test]
fn a_commit_that_is_lost_is_named_however_many_others_are() {
    let fixture = Fixture::new();
    let made = ["commit-tree", "HEAD^{tree}", "-m", "older"];
    let older = fixture.git(&made);
    fixture.git(&["update-ref", "refs/worktree/own", &older]);
    fixture.git(&["checkout", "-q", "--detach"]);
    let mut newest = String::new();
    for number in 0..12 {
        newest = fixture.commit(&number.to_string());
    }
    fixture.git(&["checkout", "-q", "task"]);
    let expected = BTreeSet::from([older.clone(), newest.clone()]);
    let lost: BTreeSet<_> = fixture.look().unwrap().into_iter().collect();
    assert_eq!(lost, expected);

    let [git_dir, common_dir] = fixture.dirs();
    fs::write(git_dir.join("MERGE_AUTOSTASH"), "").unwrap();
    let damaged = [
        fixture.look().unwrap_err(),
        put_aside(&git_dir, &common_dir).unwrap_err(),
    ];
    for error in damaged.map(|error| error.to_string()) {
        assert!(error.contains(&older) && error.contains(&newest), "{error}");
    }
}

/// What damaged the note can have damaged a ref too.
#[test]
fn a_damaged_note_is_named_also_if_nobody_can_tell_what_else_would_be_lost() {
    let fixture = Fixture::new();
    let [git_dir, common_dir] = fixture.dirs();
    let note = git_dir.join("MERGE_AUTOSTASH");
    fs::write(&note, "").unwrap();
    // Instead of a directory.
    let refs = git_dir.join("refs");
    let _ = fs::remove_dir_all(&refs);
    symlink("refs", &refs).unwrap();
    for error in [
        fixture.look().unwrap_err(),
        put_aside(&git_dir, &common_dir).unwrap_err(),
    ] {
        assert!(matches!(error, Error::Refused { .. }), "{error}");
        let error = error.to_string();
        let file = format!("the file {} is empty or damaged", note.display());
        assert!(error.starts_with(&file), "{error}");
        assert!(error.contains("which could not be listed ("), "{error}");
        assert!(error.contains(&refs.display().to_string()), "{error}");
        assert!(error.ends_with("and then delete the file"), "{error}");
    }
    // Without a damaged one, it is the error itself.
    fs::remove_file(&note).unwrap();
    let error = fixture.look().unwrap_err();
    assert!(!matches!(error, Error::Refused { .. }), "{error}");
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
    // Git could not say which file it is.
    let unread = unfinished(&git_dir.join("loop")).unwrap_err().to_string();
    let first = git_dir.join("loop").join(UNFINISHED[0].0);
    assert!(unread.contains(&first.display().to_string()), "{unread}");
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
    assert!(noted(&git_dir).unwrap().is_empty());

    let made = ["commit-tree", "HEAD^{tree}", "-m", "mine"];
    let commit = git(&place, &made);
    for name in ["MERGE_AUTOSTASH", "ORIG_HEAD"] {
        git(&place, &["update-ref", name, &commit]);
        assert!(!git_dir.join(name).exists());
        let noted = noted(&git_dir).unwrap();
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
