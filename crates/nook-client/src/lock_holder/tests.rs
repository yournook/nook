use std::fs;

use super::*;

#[test]
fn the_holder_is_the_process_whose_id_is_in_the_locked_file() {
    let home = nook_test_support::TempHome::new();
    let nook = NookDir::new(home.nook_dir());
    let holder = || LockHolder::find(&nook).unwrap();
    assert_eq!(holder(), LockHolder::Nobody);
    assert!(fs::symlink_metadata(nook.root()).is_err(), "it was created");

    fs::create_dir_all(nook.root()).unwrap();
    let lock = File::create(nook.daemon_lock()).unwrap();
    lock.lock().unwrap();
    assert_eq!(holder(), LockHolder::Daemon(None));
    let own = rustix::process::getpid();
    fs::write(nook.daemon_lock(), format!("{own}\n")).unwrap();
    assert_eq!(holder(), LockHolder::Daemon(Some(own)));

    // What a daemon wrote means nothing once its lock is free.
    drop(lock);
    assert_eq!(holder(), LockHolder::Nobody);
}
