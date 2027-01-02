use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::thread;
use std::time::Duration;

use nook_test_support::TempHome;

use super::ProjectLock;

#[test]
fn the_lock_file_and_its_directory_are_private_and_the_file_is_never_emptied() {
    let home = TempHome::new();
    let path = home.path().join("projects/app/git.lock");
    drop(ProjectLock::acquire(&path).unwrap());
    let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&path), 0o600);
    assert_eq!(mode(path.parent().unwrap()), 0o700);

    fs::write(&path, "kept").unwrap();
    drop(ProjectLock::try_acquire(&path).unwrap());
    assert_eq!(fs::read_to_string(&path).unwrap(), "kept");
}

#[test]
fn a_child_that_starts_at_that_moment_does_not_keep_the_lock() {
    let home = TempHome::new();
    let path = home.path().join("git.lock");
    let lock = ProjectLock::acquire(&path).unwrap();
    // What a child has until its program starts.
    let copy = lock.0.try_clone().unwrap();

    drop(lock);

    assert!(ProjectLock::try_acquire(&path).unwrap().is_some());
    drop(copy);
}

/// A second lock would wait for ever if it could not be shared.
#[test]
fn several_can_compare_while_a_worktree_is_created_and_nobody_else_has_the_lock() {
    let home = TempHome::new();
    let path = home.path().join("git.lock");
    let is_free = || ProjectLock::try_acquire(&path).unwrap().is_some();

    let creates = ProjectLock::acquire_to_create(&path).unwrap();
    assert!(!is_free());
    let compares = [(); 2].map(|()| ProjectLock::acquire_to_compare(&path).unwrap());
    drop(creates);

    assert!(!is_free());
    drop(compares);
    assert!(is_free());
}

/// The sleep only gives a broken lock the time to show.
#[test]
fn who_compares_or_creates_waits_for_whoever_changes_a_branch() {
    let home = TempHome::new();
    let path = home.path().join("git.lock");
    let changes = ProjectLock::acquire(&path).unwrap();

    thread::scope(|scope| {
        let compares = scope.spawn(|| ProjectLock::acquire_to_compare(&path).map(drop));
        let creates = scope.spawn(|| ProjectLock::acquire_to_create(&path).map(drop));
        thread::sleep(Duration::from_millis(300));
        let is_over = compares.is_finished() || creates.is_finished();
        drop(changes);

        assert!(!is_over);
        compares.join().unwrap().unwrap();
        creates.join().unwrap().unwrap();
    });
}
