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

/// Hides what is in `files`, where nothing may stay.
fn hide_all(files: &Path) -> Vec<String> {
    let hidden = hide(files).unwrap();
    assert_eq!(hidden.problems, [""; 0]);
    hidden.repositories
}

/// Such as those of another user, which nobody can open for Nook.
#[test]
fn what_cannot_be_looked_at_or_hidden_is_named_and_hides_nothing_else() {
    let home = TempHome::new();
    let files = home.path().join("files");
    for dir in ["a", "closed", "fixed", "z"] {
        fs::create_dir_all(files.join(dir)).unwrap();
        git(&files.join(dir), &["init", "--quiet"]);
    }
    let mode = |name: &str, mode| {
        fs::set_permissions(files.join(name), fs::Permissions::from_mode(mode)).unwrap();
    };
    mode("closed", 0);
    mode("fixed", 0o500);
    if fs::read_dir(files.join("closed")).is_ok() {
        // This is the superuser, for whom that is no obstacle.
        return;
    }

    let hidden = hide_with(&files, |_, _| Err(Errno::PERM)).unwrap();

    // The second one is not Git's anymore either, although it has its name.
    let expected = ["a/.git.kept", "fixed/.git/HEAD.kept", "z/.git.kept"];
    assert_eq!(hidden.repositories, expected);
    let begins = [
        format!(
            "Nook could not rename {}, so Git can find a repository there",
            files.join("fixed/.git").display()
        ),
        "Nook could not look at all of this, so Git can find a repository there".to_owned(),
    ];
    assert_eq!(hidden.problems.len(), 2, "{hidden:?}");
    for (problem, begins) in hidden.problems.iter().zip(begins) {
        assert!(problem.starts_with(&begins), "{problem}");
    }
    let closed = files.join("closed");
    let closed = closed.to_str().unwrap();
    assert!(hidden.problems[1].contains(closed), "{hidden:?}");
    for dir in ["a", "z"] {
        assert!(!finds_one(&files.join(dir)), "{dir}");
    }
    // Once they can be opened, the next call does the rest.
    assert_eq!(hide_all(&files).len(), 4);
}

/// What is above it gets its other name after that.
#[test]
fn what_cannot_be_hidden_is_named_by_the_path_that_it_has_then() {
    let home = TempHome::new();
    let files = home.path().join("files");
    let inner = files.join("a/.git/modules/x");
    fs::create_dir_all(inner.join("objects")).unwrap();
    fs::write(inner.join("HEAD"), "").unwrap();
    fs::set_permissions(&inner, fs::Permissions::from_mode(0o500)).unwrap();
    if fs::write(inner.join("probe"), "").is_ok() {
        return;
    }
    let hidden = hide_with(&files, |_, _| Err(Errno::PERM)).unwrap();
    assert_eq!(hidden.repositories, ["a/.git.kept"]);
    let path = files.join("a/.git.kept/modules/x/HEAD");
    assert!(path.exists());
    assert_eq!(hidden.problems.len(), 1, "{hidden:?}");
    let begins = format!("Nook could not rename {}, ", path.display());
    assert!(hidden.problems[0].starts_with(&begins), "{hidden:?}");
}

/// Its entries can be listed, but nobody can tell which of them is a repository.
#[test]
fn a_directory_that_can_only_be_listed_is_named_once() {
    let home = TempHome::new();
    let files = home.path().join("files");
    fs::create_dir_all(files.join("listed/inner")).unwrap();
    let listed = files.join("listed");
    fs::set_permissions(&listed, fs::Permissions::from_mode(0o400)).unwrap();
    if fs::metadata(listed.join("inner")).is_ok() {
        return;
    }
    let hidden = hide_with(&files, |_, _| Err(Errno::PERM)).unwrap();
    assert_eq!(hidden.repositories, [""; 0]);
    assert_eq!(hidden.problems.len(), 1, "{hidden:?}");
    assert!(hidden.problems[0].contains(listed.to_str().unwrap()));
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

    let hidden = hide_all(&files);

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
    assert_eq!(hide_all(&files), expected);
    // And a person can have it back.
    fs::rename(files.join("mirror/HEAD.kept"), files.join("mirror/HEAD")).unwrap();
    assert!(finds_one(&files.join("mirror")));
}
