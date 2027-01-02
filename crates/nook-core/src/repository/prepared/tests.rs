use std::fs;
use std::os::unix::fs::{PermissionsExt as _, symlink};
use std::path::PathBuf;

use nook_protocol::event::{CopiedFile, MadeBySetup, SharedLink, WorktreePrepared};
use nook_test_support::TempHome;

use super::{Comparison, compare, file_hash, set_aside};
use crate::Error;

/// "Edited" gives up a rule for good, so it needs a comparison that worked.
#[test]
fn only_what_was_compared_counts_as_edited() {
    use Comparison::{Edited, Same, Unclear};
    let home = TempHome::new();
    let path = |name: &str| home.path().join(name);
    fs::write(path(".env"), "TOKEN=1\n").unwrap();
    let placed = WorktreePrepared {
        copied: vec![CopiedFile {
            path: ".env".into(),
            sha256: file_hash(&path(".env")).unwrap(),
        }],
        shared: vec![SharedLink {
            path: "target".into(),
            target: "/repo/target".into(),
        }],
        ..WorktreePrepared::default()
    };
    let look = |name: &str| compare(Some(&placed), home.path(), name.as_ref());

    assert_eq!(look(".env"), Same);
    fs::set_permissions(path(".env"), fs::Permissions::from_mode(0o000)).unwrap();
    assert_eq!(look(".env"), Unclear);
    fs::remove_file(path(".env")).unwrap();
    assert_eq!(look(".env"), Unclear);
    fs::write(path(".env"), "TOKEN=2\n").unwrap();
    assert_eq!(look(".env"), Edited);
    fs::remove_file(path(".env")).unwrap();
    symlink("elsewhere", path(".env")).unwrap();
    assert_eq!(look(".env"), Edited);
    fs::remove_file(path(".env")).unwrap();
    fs::create_dir(path(".env")).unwrap();
    assert_eq!(look(".env/new"), Edited);

    assert_eq!(look("target"), Unclear);
    symlink("/repo/target", path("target")).unwrap();
    assert_eq!(look("target"), Same);
    fs::remove_file(path("target")).unwrap();
    symlink("/elsewhere", path("target")).unwrap();
    assert_eq!(look("target"), Edited);
    fs::remove_file(path("target")).unwrap();
    fs::create_dir(path("target")).unwrap();
    assert_eq!(look("target/built"), Edited);

    assert_eq!(look("never-copied"), Edited);
    assert_eq!(
        compare(None, home.path(), ".env".as_ref()),
        Edited,
        "nook put nothing there"
    );
}

/// The settings can name a file that the repository lacks and the setup makes.
#[test]
fn what_the_setup_made_counts_as_edited_only_if_it_was_compared_too() {
    use Comparison::{Edited, Same, Unclear};
    let home = TempHome::new();
    let path = |name: &str| home.path().join(name);
    fs::write(path(".env"), "TOKEN=1\n").unwrap();
    symlink("/cache", path("cache")).unwrap();
    fs::create_dir(path("modules")).unwrap();
    let made = MadeBySetup {
        files: vec![CopiedFile {
            path: ".env".into(),
            sha256: file_hash(&path(".env")).unwrap(),
        }],
        links: vec![SharedLink {
            path: "cache".into(),
            target: "/cache".into(),
        }],
        directories: vec!["modules".into()],
        ..MadeBySetup::default()
    };
    let placed = WorktreePrepared {
        made: Some(made),
        ..WorktreePrepared::default()
    };
    let look = |name: &str| compare(Some(&placed), home.path(), name.as_ref());

    for name in [".env", "cache", "modules/"] {
        assert_eq!(look(name), Same, "{name}");
    }
    assert_eq!(look("modules/new"), Edited);
    fs::set_permissions(path(".env"), fs::Permissions::from_mode(0o000)).unwrap();
    fs::remove_file(path("cache")).unwrap();
    fs::remove_dir(path("modules")).unwrap();
    for name in [".env", "cache", "modules"] {
        assert_eq!(look(name), Unclear, "{name}");
    }
    fs::remove_file(path(".env")).unwrap();
    for name in [".env", "cache", "modules"] {
        fs::write(path(name), "mine\n").unwrap();
        assert_eq!(look(name), Edited, "{name}");
    }
}

#[test]
fn a_file_that_is_not_there_any_more_stops_the_removal() {
    let home = TempHome::new();
    let worktree = home.path().join("nook-1");
    fs::create_dir(&worktree).unwrap();
    fs::write(worktree.join(".env"), "SECRET=1").unwrap();

    let removed = set_aside(&worktree, &[".env".into(), "gone".into()], |_| {
        panic!("nothing is removed")
    });

    let error = removed.unwrap_err().to_string();
    assert!(error.starts_with("could not remove gone, "), "{error}");
    assert!(worktree.join(".env").exists());
}

#[test]
fn only_the_owner_can_read_what_is_set_aside_and_it_comes_back_after_a_failure() {
    let home = TempHome::new();
    let worktree = home.path().join("nook-1");
    fs::create_dir(&worktree).unwrap();
    fs::write(worktree.join(".env"), "SECRET=1").unwrap();
    let aside = home.path().join("nook-1~prepared");
    fs::create_dir(&aside).unwrap();
    fs::write(aside.join("left by a crash"), "").unwrap();

    let removed = set_aside(&worktree, &[".env".into()], |stuck| {
        assert_eq!(stuck, Vec::<PathBuf>::new());
        assert!(!worktree.join(".env").exists());
        assert_eq!(fs::read_dir(&aside).unwrap().count(), 1);
        let mode = fs::metadata(&aside).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o700);
        Err(Error::other("git refused"))
    });

    assert_eq!(removed.unwrap_err().to_string(), "git refused");
    let content = fs::read_to_string(worktree.join(".env")).unwrap();
    assert_eq!(content, "SECRET=1");
    assert!(!aside.exists());
}

#[test]
fn what_is_in_the_way_and_cannot_be_removed_is_named_with_the_reason() {
    let home = TempHome::new();
    let worktree = home.path().join("nook-1");
    let aside = home.path().join("nook-1~prepared");
    fs::write(&aside, "a file").unwrap();

    let removed = set_aside(&worktree, &[".env".into()], |_| {
        panic!("nothing is removed")
    });

    let error = crate::system::error::describe(&removed.unwrap_err());
    let says = format!("could not remove {}, ", aside.display());
    assert!(error.starts_with(&says), "{error}");
    assert!(error.contains("Not a directory"), "{error}");
}
