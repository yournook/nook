use std::fs::{self, File};
use std::time::{Duration, UNIX_EPOCH};

use super::directory_of;
use crate::TempHome;

#[test]
fn a_binary_that_was_built_again_begins_with_no_repositories() {
    let home = TempHome::new();
    let binary = home.path().join("all-1234");
    let build_at = |second| {
        let time = UNIX_EPOCH + Duration::from_secs(second);
        File::create(&binary).unwrap().set_modified(time).unwrap();
    };
    build_at(1);
    let first = directory_of(&binary);
    fs::create_dir_all(first.join("a repository")).unwrap();
    assert_eq!(directory_of(&binary), first);
    assert!(first.join("a repository").exists(), "it is still the same");

    build_at(2);
    let second = directory_of(&binary);

    assert_ne!(second, first);
    assert!(!first.exists());
}
