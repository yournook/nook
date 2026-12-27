use super::*;

#[test]
fn only_what_may_be_no_directory_is_left_out_if_it_is_none() {
    for (kind, error, is_none) in [
        (FileType::Unknown, Errno::NOTDIR, true),
        (FileType::Unknown, Errno::LOOP, true),
        (FileType::Unknown, Errno::ACCESS, false),
        (FileType::Directory, Errno::NOTDIR, false),
        (FileType::Directory, Errno::LOOP, false),
    ] {
        assert_eq!(is_no_directory(kind, error), is_none, "{kind:?} {error}");
    }
}
