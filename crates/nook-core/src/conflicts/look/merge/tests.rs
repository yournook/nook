//! What is read from Git, without one. `../tests.rs` has what a real Git makes of real commits.

use super::*;

#[test]
fn what_git_says_of_a_merge_is_read_and_anything_else_is_no_answer() {
    let read = |printed: &str| Merged::read(printed.as_bytes());
    let tree = || Merged {
        tree: "7ee".to_owned(),
        ..Merged::default()
    };
    assert_eq!(read("7ee\0\0"), Some(tree()));
    let printed = "7ee\0a\0sub\0\0\
                   1\0a\0Auto-merging\0Auto-merging a\n\0\
                   1\0b\0Auto-merging\0Auto-merging b\n\0\
                   2\0a\0b\0CONFLICT (contents)\0Merge conflict in a\n\0\
                   1\0sub\0CONFLICT (submodule not initialized)\0no sub\n\0\
                   2\0c\0d\0CONFLICT (modify/delete)\0c deleted\n\0\
                   0\0CONFLICT (odd)\0no path\n\0";
    let expected = Merged {
        files: vec!["a".to_owned()],
        submodules: vec!["sub".to_owned()],
        both_changed: vec![b"a".to_vec(), b"b".to_vec()],
        lost: ["a", "b", "sub", "c", "d", ""].map(Into::into).into(),
        ..tree()
    };
    // Git 2.43 adds this for people.
    let advised = "Recursive merging with submodules currently only supports trivial cases.\n\
                   Please manually handle the merging of each conflicted submodule.\n";
    assert_eq!(read(&format!("{printed}{advised}")), read(printed));
    assert_eq!(read(printed), Some(expected));
    for odd in [
        "",
        "7ee\0",
        "7ee\0a\0",
        "7ee\0\0x\0a\0",
        "7ee\0\x001\0",
        "7ee\0\x002\0a\0Auto-merging\0",
        "7ee\0\x001\0a\0Auto-merging\0",
        "7ee\0\x001\0a\0Auto-merging\0cut o",
    ] {
        assert_eq!(read(odd), None, "{odd:?}");
    }
}

#[test]
fn a_path_is_touched_by_itself_its_directory_and_what_is_below_it() {
    let lost = [b"dir/a".to_vec(), b"b".to_vec()];
    for (path, expected) in [
        ("dir/a", true),
        ("dir", true),
        ("b/c", true),
        ("dir/b", false),
        ("bc", false),
    ] {
        assert_eq!(is_at(path.as_bytes(), &lost), expected, "{path}");
    }
    // Nobody knows where it is.
    assert!(is_at(b"any", &[Vec::new()]));
}

#[test]
fn a_file_has_the_name_that_it_has_in_the_repository() {
    let files = ["a", "b~c1", "b", "d~c2_0", "e~c3"].map(str::to_owned);
    assert_eq!(
        real_names(files.into(), ["c1", "c2"]),
        ["a", "b", "d", "e~c3"]
    );
}

/// docs/terminal-ui/conflicts.md, "A file that a program has to read or merge"
#[test]
fn a_program_merges_what_git_does_not_merge_by_itself() {
    let driver = Some("the merge driver \"x\"");
    let filter = Some("the filter \"x\"");
    for (default, renormalizes, merge, attribute, expected) in [
        ("text", false, "unspecified", "unspecified", None),
        ("text", false, "set", "x", None),
        ("text", false, "union", "x", None),
        ("text", false, "x", "unspecified", driver),
        ("x", false, "unspecified", "unspecified", driver),
        // The attributes say more than the default.
        ("x", false, "set", "unspecified", None),
        ("x", false, "unset", "unspecified", None),
        ("x", false, "binary", "unspecified", None),
        ("union", false, "unspecified", "unspecified", None),
        ("text", true, "unspecified", "unspecified", None),
        ("text", true, "unspecified", "unset", None),
        ("text", true, "unspecified", "x", filter),
    ] {
        let merger = Merger {
            own: Path::new("/"),
            base: "",
            default: default.to_owned(),
            renormalizes,
            starts: HashMap::new(),
            moved: HashMap::new(),
        };
        let found = merger.program(merge, attribute);
        let case = (default, renormalizes, merge, attribute);
        assert_eq!(found.as_deref(), expected, "{case:?}");
    }
}
