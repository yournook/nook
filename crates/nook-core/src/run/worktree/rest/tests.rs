use std::fs::{self, Permissions};
use std::os::unix::fs::PermissionsExt as _;

use nook_test_support::TempHome;

use super::*;

#[test]
fn what_nook_keeps_is_named_with_each_place() {
    assert_eq!(kept(&[]), None);
    let places = ["/t/7.kept/1", "/t/7.kept/2"].map(PathBuf::from);
    let says = kept(&places).unwrap();
    let start = "nook could not delete /t/7.kept/1, /t/7.kept/2: it moved this out of";
    assert!(says.starts_with(start), "{says}");
}

#[test]
fn what_was_moved_and_cannot_be_deleted_is_named_and_tried_again() {
    let home = TempHome::new();
    let parent = home.path().join("7.gone");
    let moved = parent.join("1");
    fs::create_dir_all(&moved).unwrap();
    fs::set_permissions(&parent, Permissions::from_mode(0o500)).unwrap();
    let said = delete_moved(&moved);
    fs::set_permissions(&parent, Permissions::from_mode(0o700)).unwrap();
    let said = said.unwrap();
    let start = format!("nook could not delete {}", moved.display());
    assert!(said.starts_with(&start), "{said}");
    assert!(said.ends_with("; it tries again later"), "{said}");
    assert_eq!(delete_moved(&moved), None);
}
