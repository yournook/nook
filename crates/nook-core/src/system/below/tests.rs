use std::fs::{self, Permissions};
use std::io::{Read as _, Write as _};
use std::os::unix::fs::{PermissionsExt as _, symlink};

use nook_test_support::TempHome;

use super::*;

/// With `dir/file`, and `link` to a directory elsewhere that has a `file` too.
fn fixture() -> (TempHome, Below) {
    let home = TempHome::new();
    for dir in ["below/dir", "elsewhere"] {
        fs::create_dir_all(home.path().join(dir)).unwrap();
        fs::write(home.path().join(dir).join("file"), dir).unwrap();
    }
    symlink("../elsewhere", home.path().join("below/link")).unwrap();
    let below = Below::new(&home.path().join("below")).unwrap();
    (home, below)
}

#[test]
fn nothing_is_read_or_written_through_a_link() {
    let (home, below) = fixture();
    let (file, new) = (Path::new("link/file"), Path::new("link/new"));
    assert_eq!(below.find(file).unwrap(), None);
    below.remove(file).unwrap();
    below.remove_dir(new).unwrap();
    assert!(below.open(file).is_err());
    assert!(below.open(Path::new("link")).is_err());
    assert!(below.read_link(file).is_err());
    assert!(below.create(new).is_err());
    assert!(below.create_link(new, file).is_err());
    assert!(below.create_dir(new).is_err());
    assert!(below.rename(Path::new("dir/file"), new).is_err());
    assert!(below.rename(file, Path::new("dir/file")).is_err());
    let there = fs::read_dir(home.path().join("elsewhere")).unwrap();
    assert_eq!(there.count(), 1);
    assert_eq!(
        fs::read_to_string(home.path().join("elsewhere/file")).unwrap(),
        "elsewhere"
    );
}

#[test]
fn a_path_that_leads_out_is_refused() {
    let (_home, below) = fixture();
    for path in [
        "../elsewhere/file",
        "/etc/hostname",
        "dir/../../elsewhere/file",
        "",
    ] {
        assert!(below.find(Path::new(path)).is_err(), "{path:?}");
    }
    assert!(below.create_dir(Path::new("../new")).is_err());
}

#[test]
fn what_is_at_a_path_is_found() {
    let (home, below) = fixture();
    let find = |path: &str| below.find(Path::new(path)).unwrap();
    let file = find("dir/file").unwrap();
    assert_eq!((file.kind, file.size), (FileType::RegularFile, 9));
    assert!(!file.is_dir());
    assert!(find("dir").unwrap().is_dir());
    assert_eq!(find("link").unwrap().kind, FileType::Symlink);
    for nothing in ["new", "new/file", "dir/file/new"] {
        assert_eq!(find(nothing), None, "{nothing}");
    }
    let has_dir = |path: &str| below.has_dir(Path::new(path));
    assert_eq!(
        ["dir", "dir/file", "link", "new"].map(has_dir),
        [true, false, false, false]
    );
    let target = below.read_link(Path::new("link")).unwrap();
    assert_eq!(target, Path::new("../elsewhere"));

    assert_eq!(find("dir/file"), Some(file));
    fs::write(home.path().join("below/dir/file"), "other").unwrap();
    assert_ne!(find("dir/file").unwrap().stamp, file.stamp);
}

#[test]
fn what_is_made_is_there_and_nothing_is_written_over() {
    let (home, below) = fixture();
    let (new, file) = (Path::new("a/b/new"), Path::new("dir/file"));
    assert!(below.create(new).is_err(), "nothing is above it");
    for _ in 0..2 {
        below.create_dir(Path::new("a/b")).unwrap();
    }
    below.create(new).unwrap().write_all(b"new").unwrap();
    assert!(below.create(new).is_err());
    assert!(below.create(file).is_err());
    assert!(below.create_dir(file).is_err());
    below
        .create_link(Path::new("a/link"), Path::new("b"))
        .unwrap();
    assert_eq!(
        below.read_link(Path::new("a/link")).unwrap(),
        Path::new("b")
    );

    below.rename(new, file).unwrap();
    let mut text = String::new();
    below.open(file).unwrap().read_to_string(&mut text).unwrap();
    assert_eq!(text, "new");

    assert!(below.remove(Path::new("a/b")).is_err());
    assert!(below.remove_dir(Path::new("a")).is_err());
    for _ in 0..2 {
        below.remove_dir(Path::new("a/b")).unwrap();
        below.remove(Path::new("a/link")).unwrap();
    }
    below.remove_dir(Path::new("a")).unwrap();
    assert!(!home.path().join("below/a").exists());
}

#[test]
fn a_copy_has_everything_that_the_file_had() {
    let (home, below) = fixture();
    let path = home.path().join("below/dir/file");
    fs::set_permissions(&path, Permissions::from_mode(0o751)).unwrap();
    let from = File::open(&path).unwrap();
    let flags = rustix::fs::XattrFlags::empty();
    // Not every disk of a test knows them.
    let has_attributes = fsetxattr(&from, "user.mine", b"value", flags).is_ok();
    let to = below.create(Path::new("copy")).unwrap();

    copy(&from, &to).unwrap();

    let copied = home.path().join("below/copy");
    assert_eq!(fs::read_to_string(&copied).unwrap(), "below/dir");
    assert_eq!(
        fs::metadata(&copied).unwrap().permissions().mode() & 0o777,
        0o751
    );
    if has_attributes {
        let mut value = [0; 16];
        let read = fgetxattr(&to, "user.mine", &mut value).unwrap();
        assert_eq!(value[..read], *b"value");
    }
}
