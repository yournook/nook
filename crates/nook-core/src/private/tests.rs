use std::fs;

use nook_test_support::TempHome;

use super::replace;

#[test]
fn a_file_that_cannot_be_replaced_leaves_nothing_next_to_it() {
    let home = TempHome::new();
    let dir = home.path().join("dir");
    fs::create_dir_all(dir.join("is-a-directory/file")).unwrap();

    replace(&dir.join("is-a-directory"), b"x").unwrap_err();

    assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
}
