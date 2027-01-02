use std::fs;
use std::os::unix::fs::symlink;

use nook_test_support::{TempHome, TestRepo};

use super::*;
use crate::run::worktree::clean::is_listed;

#[test]
fn a_worktree_is_unknown_only_if_every_entry_can_be_read() {
    let home = TempHome::new();
    let repo = TestRepo::init(home.path().join("repo"));
    repo.write("file", "x\n").commit("one");
    let [first, second, none] = ["a", "b", "none"].map(|name| home.path().join(name));
    let find = |worktree: &Path| git_dir_of(&repo.path().join(".git"), worktree);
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

#[test]
fn the_files_of_a_worktree_name_it_also_after_they_were_moved() {
    let home = TempHome::new();
    let worktree = home.path().join("worktree");
    let moved = home.path().join("deep/below/moved");
    let [git_dir, other] = ["a", "b"].map(|name| home.path().join(".git/worktrees").join(name));
    for dir in [&worktree, &moved, &git_dir, &other] {
        fs::create_dir_all(dir).unwrap();
    }
    let is_it = || names(&moved, &worktree, &git_dir).unwrap();
    assert!(!is_it());
    let absolute = git_dir.to_str().unwrap();
    for (written, expected) in [
        (format!("gitdir: {absolute}\n"), true),
        ("gitdir: ../.git/worktrees/a\n".to_owned(), true),
        ("gitdir: ../.git/worktrees/b\n".to_owned(), false),
        (absolute.to_owned(), false),
    ] {
        fs::write(moved.join(".git"), &written).unwrap();
        assert_eq!(is_it(), expected, "{written}");
    }
}
