use std::os::unix::fs::{PermissionsExt as _, symlink};

use nook_test_support::TempHome;

use super::*;

const HEAD: &str = "one";

/// Two directories that are the same.
struct Two {
    home: TempHome,
}

impl Two {
    fn new() -> Self {
        let two = Self {
            home: TempHome::new(),
        };
        for dir in [two.this(), two.other()] {
            fs::create_dir_all(dir.join("dir")).unwrap();
            fs::write(dir.join("dir/file"), "file\n").unwrap();
        }
        assert!(!two.has_more(Empty::Counts).unwrap());
        two
    }

    fn this(&self) -> PathBuf {
        self.home.path().join("this")
    }

    fn other(&self) -> PathBuf {
        self.home.path().join("other")
    }

    fn has_more(&self, empty: Empty) -> Result<bool, Error> {
        has_more(&self.this(), &self.other(), &[HEAD], empty)
    }
}

#[test]
fn an_empty_directory_in_the_place_of_a_file_is_more() {
    let two = Two::new();
    fs::create_dir(two.this().join("new")).unwrap();
    assert!(!two.has_more(Empty::IsNothing).unwrap());
    fs::write(two.other().join("new"), "").unwrap();
    assert!(two.has_more(Empty::IsNothing).unwrap());
}

#[test]
fn a_link_to_the_same_contents_is_more_than_the_file() {
    let two = Two::new();
    let target = two.home.path().join("target");
    // Not even its length tells the link from the file.
    let contents = "x".repeat(target.as_os_str().len());
    fs::write(&target, &contents).unwrap();
    fs::write(two.other().join("new"), &contents).unwrap();
    symlink(&target, two.this().join("new")).unwrap();
    assert!(two.has_more(Empty::IsNothing).unwrap());
}

#[test]
fn what_nobody_can_look_at_is_not_taken_for_missing() {
    let two = Two::new();
    let closed = two.other().join("dir");
    let set_mode = |mode| fs::set_permissions(&closed, fs::Permissions::from_mode(mode)).unwrap();
    set_mode(0o600);
    let looked = two.has_more(Empty::IsNothing);
    set_mode(0o700);
    let error = looked.unwrap_err().to_string();
    assert!(error.contains(closed.to_str().unwrap()), "{error}");
}
