use std::fs;

use nook_test_support::{TempHome, TestRepo};

use super::*;

/// Protects `docs/task-model.md#what-changes-while-a-task-is-closed`.
#[test]
fn what_was_ignored_once_stays_so_apart_from_what_git_tracked() {
    let home = TempHome::new();
    let repo = TestRepo::init(home.path().join("repo"));
    repo.write(
        ".gitignore",
        "own.env\nout/\nbuild/\n/nested/build\n*.log\n",
    );
    repo.commit("rules");
    for path in ["own.env", "out/deep/file", "logs/a.log", "build/made"] {
        repo.write(path, "x\n");
    }
    repo.write("build/tracked", "x\n").write("code", "x\n");
    repo.write("nested/build/only/tracked", "x\n");
    let force = ["build/tracked", "code", "nested/build/only/tracked"];
    repo.git(&[&["add", "--force"][..], &force].concat());
    repo.commit("tracked");

    let git = TaskGit::open(repo.path(), home.path().join("index")).unwrap();
    let ignored = git.ignored().unwrap();
    fs::remove_file(repo.path().join(".gitignore")).unwrap();

    for path in [
        "own.env",
        "out/deep/file",
        "out/new",
        "logs/a.log",
        "build/made",
        "build/new",
        "nested/build/new",
    ] {
        assert!(ignored.has(Path::new(path)), "{path}");
    }
    for path in [&force[..], &["new", "logs/new", "own.env2", ".gitignore"]].concat() {
        assert!(!ignored.has(Path::new(path)), "{path}");
    }
}

#[test]
fn nothing_is_ignored_without_a_rule_or_without_directories() {
    let home = TempHome::new();
    let repo = TestRepo::init(home.path().join("repo"));
    repo.write("code", "x\n").commit("code");
    let git = TaskGit::open(repo.path(), home.path().join("index")).unwrap();
    assert!(git.ignored().unwrap().is_empty());
    repo.write("deep/code", "x\n").commit("a directory");
    assert!(git.ignored().unwrap().is_empty());
}

/// Protects `docs/task-model.md#what-changes-while-a-task-is-closed`.
#[test]
fn the_note_has_a_directory_as_a_whole_and_what_is_only_staged() {
    let home = TempHome::new();
    let repo = TestRepo::init(home.path().join("repo"));
    repo.write(".gitignore", "node_modules/\n*.env\n");
    repo.write("target/.gitignore", "*\n").commit("rules");
    for number in 0..200 {
        repo.write(format!("node_modules/{number}/index.js"), "x\n");
        repo.write(format!("target/debug/{number}"), "x\n");
    }
    repo.write("own.env", "TOKEN=1\n");
    repo.git(&["add", "--force", "own.env"]);
    let index = fs::read(repo.path().join(".git/index")).unwrap();
    let git = TaskGit::open(repo.path(), home.path().join("index")).unwrap();
    let at = home.path().join("note");

    let ignored = git.ignored().unwrap();
    ignored.write(&at).unwrap();

    assert!(ignored.has(Path::new("own.env")));
    assert!(ignored.has(Path::new("target/debug/new")));
    assert_eq!(Ignored::read(&at).unwrap(), ignored);
    let size = fs::metadata(&at).unwrap().len();
    assert!(size < 100, "{size} bytes");
    assert_eq!(fs::read(repo.path().join(".git/index")).unwrap(), index);
}

#[test]
fn a_note_that_is_not_all_there_is_none() {
    let home = TempHome::new();
    let at = home.path().join("note");
    let read = || Ignored::read(&at).map_err(|error| error.to_string());
    assert!(read().unwrap_err().ends_with("is gone"));
    Ignored::default().write(&at).unwrap();
    assert!(read().unwrap().is_empty());
    for damaged in ["", "!own.env", "!own.env\0", "!own.env\0en", "own.env\0end"] {
        fs::write(&at, damaged).unwrap();
        assert!(read().unwrap_err().ends_with("is damaged"), "{damaged:?}");
    }
}

/// The first teardown can have deleted a rule, and the next one finds only what is left of them.
#[test]
fn what_was_ignored_earlier_stays_so_also_if_it_was_committed_meanwhile() {
    let of = |ignored: &[&str], tracked: &[&str]| Ignored {
        paths: ignored.iter().map(PathBuf::from).collect(),
        tracked: tracked.iter().map(PathBuf::from).collect(),
    };
    let earlier = of(&["own.env", "out"], &["out/tracked"]);
    let now = of(&["new.log", "gen"], &["gen/tracked"]);

    let both = now.and(earlier);

    for path in ["own.env", "out/a", "new.log", "gen/a"] {
        assert!(both.has(Path::new(path)), "{path}");
    }
    for path in ["out/tracked", "gen/tracked", "code"] {
        assert!(!both.has(Path::new(path)), "{path}");
    }
    let committed = of(&[""], &["own.env"]).and(of(&["own.env"], &[]));
    assert!(committed.has(Path::new("own.env")));
}
