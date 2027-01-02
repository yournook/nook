use std::collections::HashSet;
use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::process::Command;

use nook_protocol::event::MadeBySetup;
use nook_test_support::{APPLE_DOUBLE, DS_STORE, TempHome, TestRepo};

use super::{Budget, LeftOut, find_within, has_only_name_of_system, is_left_out};
use crate::system::spawn;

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

    for tight in [Budget { files: 1, ..ROOM }, Budget { bytes: 10, ..ROOM }] {
        let made = find(tight, &repo, &[]);
        assert_eq!(files(&made), ["src/new", "z/3"], "{tight:?}");
        assert_eq!(dirs(&made), ["a"], "{tight:?}");
        assert_eq!(entries(&made), ["/a/+", "/src/new", "/z/"], "{tight:?}");
    }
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
    for (path, expected) in [
        ("many/3", true),
        ("many/a/b", true),
        ("same", true),
        ("same-not", false),
        ("src/same", false),
    ] {
        let is_out = is_left_out(repo.path(), &paths, Path::new(path));
        assert_eq!(is_out, expected, "{path}");
    }
}

/// docs/task-model.md#what-nook-commits
#[test]
fn a_file_is_from_macos_only_with_such_a_name_and_such_a_content() {
    let home = TempHome::new();
    let repo = TestRepo::at(home.path().join("repo"));
    let is_from_macos = |path: &str| {
        let is_out = is_left_out(repo.path(), &HashSet::new(), Path::new(path));
        let has_name = is_out || has_only_name_of_system(&repo.path().join(path));
        (has_name, is_out)
    };
    for (path, content, expected) in [
        (".DS_Store", DS_STORE, (true, true)),
        ("src/.DS_Store", DS_STORE, (true, true)),
        ("src/._code", APPLE_DOUBLE, (true, true)),
        ("other/.DS_Store", APPLE_DOUBLE, (true, false)),
        ("other/._code", DS_STORE, (true, false)),
        ("other/._text", "a text", (true, false)),
        ("other/._short", &APPLE_DOUBLE[..3], (true, false)),
        ("other/._empty", "", (true, false)),
        ("DS_Store", DS_STORE, (false, false)),
        ("._src/code", APPLE_DOUBLE, (false, false)),
    ] {
        let full = repo.path().join(path);
        fs::create_dir_all(full.parent().unwrap()).unwrap();
        fs::write(full, content).unwrap();
        assert_eq!(is_from_macos(path), expected, "{path}");
    }
    symlink("_code", repo.path().join("src/._link")).unwrap();
    symlink("._code", repo.path().join("src/._to_one")).unwrap();
    let pipe = repo.path().join("src/._pipe");
    let made = spawn::output(Command::new("mkfifo").arg(pipe)).unwrap();
    assert!(made.status.success());
    for path in [
        "._src",
        "src/._link",
        "src/._to_one",
        "src/._pipe",
        "._gone",
    ] {
        assert_eq!(is_from_macos(path), (true, false), "{path}");
    }
}
