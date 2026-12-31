use std::collections::HashSet;
use std::fs;
use std::os::unix::fs::{PermissionsExt as _, symlink};
use std::path::PathBuf;

use nook_protocol::event::{CopiedFile, WorktreePrepared};
use nook_test_support::{TempHome, TestRepo};

use super::{
    branch_commit, can_be_read, check_no_changes, delete_branch, has_worktree, is_detached,
    is_listed, is_locked, is_on_another_branch, remove_worktree,
};
use crate::Error;
use crate::records::task::samples::task;
use crate::records::task::{Task, TaskState};
use crate::repository::prepared::{file_hash, unchanged};
use crate::repository::task_git::TaskGit;
use crate::repository::task_git::fixture::Fixture;
use crate::system::files::canonical;

/// Nook does not commit in a submodule. So a change in there is for a person, but only if it is
/// certain that it is one.
#[test]
fn a_copy_in_an_empty_submodule_needs_a_person_only_if_it_was_edited() {
    let fixture = Fixture::new();
    let sub = fixture.repo.path().join("sub");
    fs::remove_dir_all(&sub).unwrap();
    fs::create_dir(&sub).unwrap();
    let copy = sub.join("local");
    fs::write(&copy, "TOKEN=1\n").unwrap();
    let placed = WorktreePrepared {
        copied: vec![CopiedFile {
            path: "sub/local".into(),
            sha256: file_hash(&copy).unwrap(),
        }],
        ..WorktreePrepared::default()
    };
    let look = || {
        let git = fixture.git();
        git.read("HEAD").unwrap();
        let same = unchanged(&placed, fixture.repo.path());
        check_no_changes(&git, &same)
    };
    assert_eq!(look().unwrap(), [PathBuf::from("sub/local")]);

    fs::set_permissions(&copy, fs::Permissions::from_mode(0o000)).unwrap();
    let error = look().unwrap_err();
    assert!(error.to_string().contains("sub/local"), "{error}");
    assert!(!matches!(error, Error::Refused { .. }), "{error:?}");

    fs::set_permissions(&copy, fs::Permissions::from_mode(0o600)).unwrap();
    fs::write(&copy, "TOKEN=2\n").unwrap();
    let error = look().unwrap_err();
    assert!(matches!(error, Error::Refused { .. }), "{error:?}");
}

/// Somebody can change a file right after the commit of Nook. The next commit has it.
#[test]
fn a_change_that_nook_can_commit_is_not_for_a_person() {
    let fixture = Fixture::new();
    fs::write(fixture.repo.path().join("new"), "x\n").unwrap();

    let error = check_no_changes(&fixture.git(), &HashSet::new()).unwrap_err();

    assert!(error.to_string().contains("?? new"), "{error}");
    assert!(!matches!(error, Error::Refused { .. }), "{error:?}");
}

#[test]
fn a_change_is_not_certain_if_its_file_cannot_be_read_now() {
    let home = TempHome::new();
    let dir = home.path().join("dir");
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("file"), "x\n").unwrap();
    for certain in [" M dir/file", " D dir/gone", " D dir/file/gone", "?? dir"] {
        assert!(can_be_read(home.path(), certain), "{certain}");
    }

    let allow = |path: &PathBuf, mode| {
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    };
    allow(&dir.join("file"), 0o000);
    assert!(!can_be_read(home.path(), " M dir/file"));
    allow(&dir, 0o000);
    assert!(!can_be_read(home.path(), " D dir/gone"));
    allow(&dir, 0o700);
}

/// The system says without links where a process works, also after the directories are gone.
#[test]
fn a_link_above_directories_that_are_gone_is_resolved() {
    let home = TempHome::new();
    fs::create_dir(home.path().join("disk")).unwrap();
    let link = home.path().join("link");
    std::os::unix::fs::symlink("disk", &link).unwrap();
    let home = home.path().canonicalize().unwrap();
    for below in ["", "app", "app/worktrees/nook-1"] {
        assert_eq!(canonical(&link.join(below)), home.join("disk").join(below));
    }
}

/// Git is forced only if nothing else would be lost.
#[test]
fn a_prepared_file_in_a_read_only_directory_goes_with_the_worktree_but_not_with_a_change() {
    let home = TempHome::new();
    let repo = TestRepo::init(home.path().join("repo"));
    repo.write("code", "x").commit("one");
    let worktree = home.path().join("worktree");
    repo.git(&["worktree", "add", "-q", worktree.to_str().unwrap()]);
    let mods = worktree.join("mods");
    fs::create_dir(&mods).unwrap();
    fs::write(mods.join("file"), "x").unwrap();
    fs::set_permissions(&mods, fs::Permissions::from_mode(0o500)).unwrap();
    let git = TaskGit::open(&worktree, home.path().join("index")).unwrap();
    let prepared = [PathBuf::from("mods/file")];
    let remove = || remove_worktree(repo.path(), &worktree, Some(&git), &prepared, &[], None);

    fs::write(worktree.join("code"), "changed").unwrap();
    let error = remove().unwrap_err().to_string();
    assert!(error.contains("uncommitted changes"), "{error}");
    assert!(mods.join("file").exists());

    fs::write(worktree.join("code"), "x").unwrap();
    assert_eq!(remove().unwrap(), None);
    assert!(!worktree.exists());
}

#[test]
fn only_the_worktree_that_is_locked_counts_as_locked() {
    let home = TempHome::new();
    let repo = TestRepo::init(home.path().join("repo"));
    repo.write("file", "one").commit("one");
    let [before, locked, after] = ["a", "b", "c"].map(|name| {
        let worktree = home.path().join(name);
        repo.git(&["worktree", "add", "-q", worktree.to_str().unwrap()]);
        worktree
    });
    let is_locked = |worktree| is_locked(repo.path(), worktree).unwrap();
    assert!(!is_locked(&locked));

    repo.git(&["worktree", "lock", locked.to_str().unwrap()]);

    assert!(is_locked(&locked));
    assert!(!is_locked(&before) && !is_locked(&after));
}

#[test]
fn a_branch_that_moved_after_it_was_compared_is_not_deleted() {
    let home = TempHome::new();
    let repo = TestRepo::init(home.path().join("repo"));
    let compared = repo.write("file", "one").commit("one");
    repo.git(&["switch", "-q", "-c", "task"]);
    let moved = repo.write("file", "two").commit("two");
    repo.git(&["switch", "-q", "main"]);

    let deleted = delete_branch(repo.path(), "task", &compared);

    let message = deleted.unwrap_err().to_string();
    let failed = format!("git update-ref --no-deref -d refs/heads/task {compared} failed: ");
    assert!(message.starts_with(&failed), "{message}");
    assert!(message.contains("but expected"), "{message}");
    let commit = branch_commit(repo.path(), "task").unwrap();
    assert_eq!(commit, Some(moved.clone()));
    delete_branch(repo.path(), "task", &moved).unwrap();
    assert_eq!(branch_commit(repo.path(), "task").unwrap(), None);
}

#[test]
fn the_branch_that_an_alias_points_to_is_not_deleted() {
    let home = TempHome::new();
    let repo = TestRepo::init(home.path().join("repo"));
    let commit = repo.write("file", "one").commit("one");
    repo.git(&["symbolic-ref", "refs/heads/task", "refs/heads/main"]);

    delete_branch(repo.path(), "task", &commit).unwrap();

    let branches = repo.git(&["for-each-ref", "--format=%(refname)"]);
    assert_eq!(branches, "refs/heads/main");
}

#[test]
fn a_task_has_its_worktree_only_on_its_branch_and_nobody_can_tell_if_git_cannot_read_it() {
    let home = TempHome::new();
    let repo = TestRepo::init(home.path().join("repo"));
    repo.write("file", "one").commit("one");
    let mut task = task(TaskState::Failed);
    task.worktree = home.path().join("worktree");
    let has_worktree = |task: &Task| has_worktree(repo.path(), task);
    assert!(!has_worktree(&task).unwrap());
    let worktree = task.worktree.to_str().unwrap();
    repo.git(&["worktree", "add", "-q", "-b", &task.branch, worktree]);
    assert!(has_worktree(&task).unwrap());

    let mut other = task.clone();
    other.branch = "main".to_owned();
    assert!(!has_worktree(&other).unwrap());

    // A link to itself cannot be read, also by root. Git leaves the entry out.
    let pointer = repo.path().join(".git/worktrees/worktree/gitdir");
    fs::remove_file(&pointer).unwrap();
    symlink("gitdir", &pointer).unwrap();
    let error = has_worktree(&task).unwrap_err();
    assert!(error.to_string().contains("gitdir"), "{error}");
}

/// In the middle of a rebase, Git has no branch for it, but it is still that of the task.
#[test]
fn a_worktree_is_on_another_branch_or_on_none_only_if_it_is_there() {
    let home = TempHome::new();
    let repo = TestRepo::init(home.path().join("repo"));
    repo.write("file", "one").commit("one");
    let mut task = task(TaskState::Failed);
    task.worktree = home.path().join("worktree");
    let found = || {
        let is_on_another = is_on_another_branch(repo.path(), &task).unwrap();
        (is_on_another, is_detached(repo.path(), &task).unwrap())
    };
    let (on_another, detached, neither) = ((true, false), (false, true), (false, false));
    // The repository itself is on another one.
    assert_eq!(found(), neither);
    let worktree = task.worktree.to_str().unwrap();
    repo.git(&["worktree", "add", "-q", "-b", &task.branch, worktree]);
    assert_eq!(found(), neither);
    repo.git(&["-C", worktree, "switch", "-q", "--detach"]);
    assert_eq!(found(), detached);
    repo.git(&["-C", worktree, "switch", "-q", "-c", "other"]);
    assert_eq!(found(), on_another);

    fs::remove_dir_all(&task.worktree).unwrap();
    assert_eq!(found(), neither);
}

#[test]
fn a_worktree_is_listed_until_git_forgets_it_also_without_its_directory() {
    let home = TempHome::new();
    let repo = TestRepo::init(home.path().join("repo"));
    repo.write("file", "one").commit("one");
    let worktree = home.path().join("worktree");
    assert!(!is_listed(repo.path(), &worktree).unwrap());

    repo.git(&["worktree", "add", "--detach", worktree.to_str().unwrap()]);
    assert!(is_listed(repo.path(), &worktree).unwrap());

    fs::remove_dir_all(&worktree).unwrap();
    assert!(is_listed(repo.path(), &worktree).unwrap());

    repo.git(&["worktree", "prune"]);
    assert!(!is_listed(repo.path(), &worktree).unwrap());
}
