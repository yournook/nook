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
    assert!(git.ignored().unwrap().paths().is_empty());
    repo.write("deep/code", "x\n").commit("a directory");
    assert!(git.ignored().unwrap().paths().is_empty());
}
