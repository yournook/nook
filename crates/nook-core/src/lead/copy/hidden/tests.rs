use std::fs;
use std::os::unix::fs::{PermissionsExt as _, symlink};

use nook_test_support::{TempHome, git};

use super::*;

/// Whether Git finds a repository from the directory `dir` on, which has none above it.
fn finds_one(dir: &Path) -> bool {
    let mut git = std::process::Command::new("git");
    git.args(["rev-parse", "--git-dir"]).current_dir(dir);
    crate::spawn::output(&mut git).unwrap().status.success()
}

#[test]
fn git_finds_no_repository_in_what_is_kept_wherever_somebody_goes() {
    let home = TempHome::new();
    let files = home.path().join("files");
    for dir in ["", "a/nested", "locked/b", "linked"] {
        fs::create_dir_all(files.join(dir)).unwrap();
    }
    for dir in ["", "a/nested", "locked/b"] {
        git(&files.join(dir), &["init", "--quiet"]);
    }
    git(&files, &["init", "--quiet", "--bare", "mirror"]);
    // One whose objects are elsewhere.
    fs::create_dir(files.join("shares")).unwrap();
    fs::copy(files.join("mirror/HEAD"), files.join("shares/HEAD")).unwrap();
    fs::write(files.join("shares/commondir"), "../mirror\n").unwrap();
    symlink(files.join("a/nested/.git"), files.join("linked/.git")).unwrap();
    // The name is taken.
    fs::write(files.join("a/nested/.git.kept"), "").unwrap();
    // This is none.
    fs::create_dir(files.join("notes")).unwrap();
    fs::write(files.join("notes/HEAD"), "").unwrap();
    let mode = |name: &str, mode| {
        fs::set_permissions(files.join(name), fs::Permissions::from_mode(mode)).unwrap();
    };
    mode("locked/b", 0o500);
    mode("locked", 0o300);

    let hidden = hide(&files).unwrap();

    let expected = [
        ".git.kept",
        "a/nested/.git.kept",
        "a/nested/.git.kept.2",
        "linked/.git.kept",
        "locked/b/.git.kept",
        "mirror/HEAD.kept",
        "shares/HEAD.kept",
    ];
    assert_eq!(hidden, expected);
    for dir in [
        "",
        ".git.kept",
        ".git.kept/refs",
        "a/nested",
        "a/nested/.git.kept.2",
        "linked",
        "locked/b",
        "mirror",
        "shares",
    ] {
        assert!(!finds_one(&files.join(dir)), "{dir}");
    }
    assert!(files.join("notes/HEAD").exists());
    // The next daemon goes on with it.
    assert_eq!(hide(&files).unwrap(), expected);
    // And a person can have it back.
    fs::rename(files.join("mirror/HEAD.kept"), files.join("mirror/HEAD")).unwrap();
    assert!(finds_one(&files.join("mirror")));
}
