use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::PathBuf;

use nook_test_support::TempHome;

use super::set_aside;
use crate::Error;

#[test]
fn a_file_that_is_not_there_any_more_stops_the_removal() {
    let home = TempHome::new();
    let worktree = home.path().join("nook-1");
    fs::create_dir(&worktree).unwrap();
    fs::write(worktree.join(".env"), "SECRET=1").unwrap();

    let removed = set_aside(&worktree, &[".env".into(), "gone".into()], |_| {
        panic!("nothing is removed")
    });

    let error = removed.unwrap_err().to_string();
    assert!(error.starts_with("could not remove gone, "), "{error}");
    assert!(worktree.join(".env").exists());
}

#[test]
fn only_the_owner_can_read_what_is_set_aside_and_it_comes_back_after_a_failure() {
    let home = TempHome::new();
    let worktree = home.path().join("nook-1");
    fs::create_dir(&worktree).unwrap();
    fs::write(worktree.join(".env"), "SECRET=1").unwrap();
    let aside = home.path().join("nook-1~prepared");
    fs::create_dir(&aside).unwrap();
    fs::write(aside.join("left by a crash"), "").unwrap();

    let removed = set_aside(&worktree, &[".env".into()], |stuck| {
        assert_eq!(stuck, Vec::<PathBuf>::new());
        assert!(!worktree.join(".env").exists());
        assert_eq!(fs::read_dir(&aside).unwrap().count(), 1);
        let mode = fs::metadata(&aside).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o700);
        Err(Error::other("git refused"))
    });

    assert_eq!(removed.unwrap_err().to_string(), "git refused");
    let content = fs::read_to_string(worktree.join(".env")).unwrap();
    assert_eq!(content, "SECRET=1");
    assert!(!aside.exists());
}
