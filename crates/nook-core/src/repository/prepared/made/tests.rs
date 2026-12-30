use std::collections::HashSet;
use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

use nook_protocol::event::MadeBySetup;
use nook_test_support::{TempHome, TestRepo};

use super::{Budget, LeftOut, find_within, is_below};

const ROOM: Budget = Budget {
    files: 3,
    bytes: 30,
    entries: 10,
};

fn repo(home: &TempHome) -> TestRepo {
    let repo = TestRepo::init(home.path().join("repo"));
    repo.write("src/code", "x").commit("base");
    repo
}

fn find(budget: Budget, repo: &TestRepo, others: &[&str]) -> MadeBySetup {
    let others = others.iter().map(PathBuf::from).collect();
    find_within(budget, repo.path(), &others).unwrap()
}

/// The line for the `.gitignore` of each entry, with `+` if it is left out as a whole.
fn entries(made: &MadeBySetup) -> Vec<String> {
    let entries = made.entries.iter();
    entries
        .map(|entry| entry.ignore.clone() + if entry.as_a_whole { "+" } else { "" })
        .collect()
}

fn files(made: &MadeBySetup) -> Vec<&str> {
    let files = made.files.iter();
    files.map(|file| file.path.to_str().unwrap()).collect()
}

fn dirs(made: &MadeBySetup) -> Vec<&str> {
    let dirs = made.directories.iter();
    dirs.map(|dir| dir.to_str().unwrap()).collect()
}

#[test]
fn every_file_is_recorded_as_long_as_there_is_room() {
    let home = TempHome::new();
    let repo = repo(&home);
    repo.write("a/1", "0123456789")
        .write("a/b/2", "0123456789")
        .write("src/new", "a large file without a directory of its own")
        .write("z/3", "0123456789");

    let made = find(ROOM, &repo, &[]);
    assert_eq!(files(&made), ["a/1", "a/b/2", "src/new", "z/3"]);
    assert_eq!(entries(&made), ["/a/", "/src/new", "/z/"]);
    assert_eq!(dirs(&made), Vec::<&str>::new());

    // What does not fit leaves the room to what comes after it.
    for tight in [Budget { files: 1, ..ROOM }, Budget { bytes: 10, ..ROOM }] {
        let made = find(tight, &repo, &[]);
        assert_eq!(files(&made), ["src/new", "z/3"], "{tight:?}");
        assert_eq!(dirs(&made), ["a"], "{tight:?}");
        assert_eq!(entries(&made), ["/a/+", "/src/new", "/z/"], "{tight:?}");
    }
    // What fitted took its room.
    for tight in [Budget { files: 2, ..ROOM }, Budget { bytes: 29, ..ROOM }] {
        let made = find(tight, &repo, &[]);
        assert_eq!(files(&made), ["a/1", "a/b/2", "src/new"], "{tight:?}");
        assert_eq!(dirs(&made), ["z"], "{tight:?}");
    }
    let made = find(Budget { entries: 2, ..ROOM }, &repo, &[]);
    assert_eq!(entries(&made), ["/a/", "/src/new"]);
}

#[test]
fn sixteen_mebibytes_are_compared_and_no_more() {
    let home = TempHome::new();
    let repo = repo(&home);
    for (path, bytes) in [
        ("a/small", 2 * 1024 * 1024),
        ("b/large", 14 * 1024 * 1024 + 1),
    ] {
        let file = repo.write(path, "").path().join(path);
        let file = fs::File::options().write(true).open(file).unwrap();
        file.set_len(bytes).unwrap();
    }

    let made = super::find(repo.path(), &HashSet::new()).unwrap();

    assert_eq!(files(&made), ["a/small"]);
    assert_eq!(dirs(&made), ["b"]);
}

#[test]
fn a_repository_of_its_own_is_left_out_as_a_whole() {
    let home = TempHome::new();
    let repo = repo(&home);
    repo.write("vendor/made", "x").write("z/made", "x");
    TestRepo::init(repo.path().join("vendor/lib")).write("x", "x");

    let made = super::find(repo.path(), &HashSet::new()).unwrap();

    assert_eq!(dirs(&made), ["vendor/lib"]);
    assert_eq!(files(&made), ["vendor/made", "z/made"]);
    assert_eq!(entries(&made), ["/vendor/+", "/z/"]);
}

#[test]
fn the_work_of_others_is_not_recorded_and_its_directory_is_not_named() {
    let home = TempHome::new();
    let repo = repo(&home);
    repo.write("a/made", "x").write("a/work", "x");

    let made = find(ROOM, &repo, &["a/work"]);
    assert_eq!(files(&made), ["a/made"]);
    assert_eq!(entries(&made), ["/a/made"]);

    let made = find(Budget { files: 0, ..ROOM }, &repo, &["a/work"]);
    assert_eq!(made, MadeBySetup::default());
    let made = find(ROOM, &repo, &["a/work", "a/made"]);
    assert_eq!(made, MadeBySetup::default());
}

#[test]
fn a_line_for_the_gitignore_matches_only_what_it_was_made_from() {
    let home = TempHome::new();
    let repo = repo(&home);
    repo.write("a*b?c[d]e\\f ", "x");
    let made = find(ROOM, &repo, &[]);
    assert_eq!(entries(&made), ["/a\\*b\\?c\\[d]e\\\\f\\ "]);

    repo.write("aXbYcde", "x")
        .write("src/a*b?c[d]e\\f ", "x")
        .write(".gitignore", format!("{}\n", made.entries[0].ignore));

    let made = find(ROOM, &repo, &[".gitignore"]);
    assert_eq!(files(&made), ["aXbYcde", "src/a*b?c[d]e\\f "]);
}

#[test]
fn what_was_changed_since_is_not_left_out_except_in_a_directory_as_a_whole() {
    let home = TempHome::new();
    let repo = repo(&home);
    for file in ["edited", "gone", "same", "many/1", "many/2", "tool/x"] {
        repo.write(file, "x");
    }
    TestRepo::init(repo.path().join("nested")).write("x", "x");
    for link in ["link", "moved-link"] {
        symlink("src", repo.path().join(link)).unwrap();
    }
    let made = find(Budget { files: 0, ..ROOM }, &repo, &[]);
    assert_eq!(dirs(&made), ["many", "nested", "tool"]);
    assert_eq!(made.links.len(), 2);
    let left_out = LeftOut {
        placed: vec![".env".into()],
        made,
    };

    repo.write("edited", "y")
        .write("many/1", "y")
        .write("many/3", "x");
    fs::remove_file(repo.path().join("gone")).unwrap();
    fs::remove_file(repo.path().join("moved-link")).unwrap();
    symlink("many", repo.path().join("moved-link")).unwrap();
    fs::remove_dir_all(repo.path().join("tool")).unwrap();
    repo.write("tool", "a file now");

    let expected = [".env", "link", "many", "nested", "same"];
    let expected: HashSet<PathBuf> = expected.iter().map(PathBuf::from).collect();
    let paths = left_out.paths_in(repo.path());
    assert_eq!(paths, expected);
    for (path, is_left_out) in [
        ("many/3", true),
        ("many/a/b", true),
        ("same", true),
        ("same-not", false),
        ("src/same", false),
    ] {
        assert_eq!(is_below(&paths, Path::new(path)), is_left_out, "{path}");
    }
}
