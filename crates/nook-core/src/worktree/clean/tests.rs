use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::PathBuf;

use nook_test_support::{TempHome, TestRepo};

use super::{branch_commit, canonical, delete_branch, is_listed, is_locked, remove_worktree};
use crate::task_git::TaskGit;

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
fn a_worktree_is_listed_until_git_forgets_it_also_without_its_directory() {
    let home = TempHome::new();
    let repo = TestRepo::init(home.path().join("repo"));
    repo.write("file", "one").commit("one");
    let worktree = home.path().join("trial");
    assert!(!is_listed(repo.path(), &worktree).unwrap());

    repo.git(&["worktree", "add", "--detach", worktree.to_str().unwrap()]);
    assert!(is_listed(repo.path(), &worktree).unwrap());

    fs::remove_dir_all(&worktree).unwrap();
    assert!(is_listed(repo.path(), &worktree).unwrap());

    repo.git(&["worktree", "prune"]);
    assert!(!is_listed(repo.path(), &worktree).unwrap());
}
