use std::fs::{self, File};
use std::os::unix::fs::symlink;

use nook_test_support::TempHome;

use super::*;

#[test]
fn only_what_may_be_no_directory_is_left_out_if_it_is_none() {
    let home = TempHome::new();
    let at = |name| home.path().join(name);
    fs::create_dir(at("dir")).unwrap();
    fs::write(at("file"), "").unwrap();
    symlink("dir", at("link")).unwrap();
    let dir = File::open(home.path()).unwrap();
    let open = |name, kind| open(&dir, name, kind).map(|opened| opened.is_some());
    for kind in [FileType::Unknown, FileType::Directory] {
        assert_eq!(open(c"dir", kind), Ok(true));
        assert_eq!(open(c"gone", kind), Err(Errno::NOENT));
    }
    for name in [c"file", c"link"] {
        assert_eq!(open(name, FileType::Unknown), Ok(false), "{name:?}");
        assert!(open(name, FileType::Directory).is_err(), "{name:?}");
    }
}
