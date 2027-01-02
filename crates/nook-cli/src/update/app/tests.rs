use nook_test_support::TempHome;

use super::*;

#[test]
fn an_app_with_a_file_that_cannot_be_read_is_not_whole() {
    let home = TempHome::new();
    let deep = home.path().join("Contents/MacOS");
    fs::create_dir_all(&deep).unwrap();
    let program = deep.join("nook");
    fs::write(&program, "text").unwrap();
    assert!(sync(home.path()).is_ok());
    fs::set_permissions(&program, Permissions::from_mode(0o000)).unwrap();
    assert!(sync(home.path()).is_err());
}
