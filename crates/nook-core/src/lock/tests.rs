use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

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
