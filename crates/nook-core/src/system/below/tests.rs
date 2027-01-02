use std::fs;
use std::io::ErrorKind;
use std::os::unix::fs::{PermissionsExt as _, symlink};
use std::process::Command;

use nook_test_support::TempHome;

use super::*;

struct Fixture {
    home: TempHome,
    below: Below,
}

impl Fixture {
    fn new() -> Self {
        let home = TempHome::new();
        let top = home.path().join("top");
        fs::create_dir_all(top.join("dir/deep")).unwrap();
        fs::write(top.join("dir/deep/file"), "inside").unwrap();
        fs::create_dir(home.path().join("outside")).unwrap();
        fs::write(home.path().join("outside/file"), "outside").unwrap();
        symlink("../outside", top.join("link")).unwrap();
        let below = Below::open(&top).unwrap();
        Self { home, below }
    }

    fn find<'p>(&self, path: &'p str) -> Option<Spot<'p>> {
        self.below.find(Path::new(path)).unwrap()
    }

    fn outside(&self) -> String {
        fs::read_to_string(self.home.path().join("outside/file")).unwrap()
    }
}

#[test]
fn nothing_is_found_or_made_behind_a_link() {
    let fixture = Fixture::new();
    assert!(fixture.find("link/file").is_none());
    assert!(fixture.find("dir/missing/file").is_none());
    assert!(fixture.find("dir/deep/file/more").is_none());
    for path in ["link/file", "link/new/file", "dir/deep/file/more"] {
        fixture.below.make_way(Path::new(path)).unwrap_err();
    }
    assert!(!fixture.home.path().join("outside/new").exists());
    for path in ["../outside/file", "dir/../link", "/etc/passwd", ""] {
        fixture.below.find(Path::new(path)).unwrap_err();
    }
    let top = fixture.home.path().join("top");
    Below::open(&top.join("link")).unwrap_err();
}

#[test]
fn a_link_is_what_it_is_and_not_what_it_leads_to() {
    let fixture = Fixture::new();
    let top = fixture.home.path().join("top");
    symlink("../../outside/file", top.join("dir/to-file")).unwrap();
    let link = fixture.find("dir/to-file").unwrap();
    assert_eq!(link.kind().unwrap(), Some(Kind::Link));
    link.open().unwrap_err();
    assert_eq!(link.target().unwrap(), Path::new("../../outside/file"));
    link.copy_from(&File::open(top.join("dir/deep/file")).unwrap())
        .unwrap_err();
    link.remove().unwrap();
    assert_eq!(link.kind().unwrap(), None);
    link.remove().unwrap();
    assert_eq!(fixture.outside(), "outside");
}

#[test]
fn each_kind_is_told_from_the_others() {
    let fixture = Fixture::new();
    let fifo = fixture.home.path().join("top/fifo");
    let made = crate::system::spawn::output(Command::new("mkfifo").arg(fifo)).unwrap();
    assert!(made.status.success(), "{made:?}");
    for (path, kind) in [
        ("dir/deep/file", Some(Kind::File)),
        ("dir/deep", Some(Kind::Dir)),
        ("link", Some(Kind::Link)),
        ("fifo", Some(Kind::Other)),
        ("dir/new", None),
    ] {
        assert_eq!(fixture.find(path).unwrap().kind().unwrap(), kind, "{path}");
    }
    let fifo = fixture.find("fifo").unwrap();
    assert!(!fifo.open().unwrap().metadata().unwrap().is_file());
}

#[test]
fn a_copy_has_the_mode_and_the_extended_attributes() {
    let fixture = Fixture::new();
    let from = fixture.home.path().join("top/dir/deep/file");
    fs::set_permissions(&from, fs::Permissions::from_mode(0o751)).unwrap();
    let from = File::open(from).unwrap();
    // Not every disk of a test machine has them.
    let set = |name, value| fsetxattr(&from, name, value, XattrFlags::empty()).is_ok();
    let has_them = set("user.empty", b"") && set("user.nook", b"kept");

    let made = fixture.below.make_way(Path::new("a/b/copy")).unwrap();
    let beside = made.beside(OsStr::new("beside")).unwrap();
    beside.copy_from(&from).unwrap();
    let exists = beside.copy_from(&from).unwrap_err();
    assert_eq!(exists.kind(), ErrorKind::AlreadyExists);
    beside.rename(&made).unwrap();

    assert_eq!(beside.kind().unwrap(), None);
    let copy = made.open().unwrap();
    assert_eq!(io::read_to_string(&copy).unwrap(), "inside");
    let permissions = copy.metadata().unwrap().permissions();
    assert_eq!(permissions.mode() & 0o777, 0o751);
    if has_them {
        let mut value = [0; 9];
        let length = fgetxattr(&copy, "user.nook", &mut value[..]).unwrap();
        assert_eq!(&value[..length], b"kept");
        assert_eq!(fgetxattr_query(&copy, "user.empty").unwrap(), 0);
    }
}

#[test]
fn only_an_empty_directory_is_removed() {
    let fixture = Fixture::new();
    let deep = fixture.find("dir/deep").unwrap();
    deep.remove_dir().unwrap_err();
    deep.make_dir().unwrap_err();
    let file = fixture.find("dir/deep/file").unwrap();
    file.remove().unwrap();
    deep.remove_dir().unwrap();
    deep.remove_dir().unwrap();
    assert_eq!(deep.kind().unwrap(), None);
    deep.make_dir().unwrap();
    deep.beside(OsStr::new("link"))
        .unwrap()
        .link_to(Path::new("elsewhere"))
        .unwrap();
    let link = fixture.find("dir/link").unwrap();
    assert_eq!(link.target().unwrap(), Path::new("elsewhere"));
}
