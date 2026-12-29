use std::fs::File;

use nook_test_support::{TempHome, TestRepo};

use super::*;
use crate::git::git;
use crate::task::TaskId;

#[test]
fn the_settings_that_count_are_written_as_git_reads_them() {
    let found = "core.eol\nlf\0core.ignorecase\0merge.renames\na \"b\\\nc\0broken\0";
    let expected = "[core]\n\trepositoryformatversion = 1\n\
                    [core]\n\teol = \"lf\"\n\
                    [core]\n\tignorecase = \"true\"\n\
                    [merge]\n\trenames = \"a \\\"b\\\\\\nc\"\n";
    assert_eq!(config(found), expected);
}

/// An agent can put anything there, and a device has no end.
#[test]
fn only_a_file_that_is_not_too_large_is_read() {
    let home = TempHome::new();
    let path = |name| home.path().join(name);
    let read = |name| read_file(&path(name)).map_err(|error| error.to_string());
    fs::write(path("small"), "x").unwrap();
    symlink(path("small"), path("link")).unwrap();
    symlink("/dev/zero", path("device")).unwrap();
    for (name, bytes) in [("full", MAX_BYTES), ("large", MAX_BYTES + 1)] {
        File::create(path(name)).unwrap().set_len(bytes).unwrap();
    }
    assert_eq!(read("none"), Ok(None));
    assert_eq!(read("small"), Ok(Some(b"x".to_vec())));
    assert_eq!(read("link"), Ok(Some(b"x".to_vec())));
    ensure_file(&path("full")).unwrap();
    let why = |name| read(name).unwrap_err();
    assert!(why("device").ends_with("it is no file"));
    assert!(why("large").ends_with("it is too large"));
}

/// The same for what is copied of a repository and of a worktree. Each would fill the memory.
#[test]
fn a_device_in_place_of_a_file_of_git_is_not_copied() {
    let home = TempHome::new();
    let repo = TestRepo::init(home.path().join("repo"));
    let head = repo.write("a", "x\n").commit("a commit");
    let common_dir = repo.path().join(".git");
    share_objects(home.path(), &common_dir).unwrap();
    let worktree = home.path().join("w1");
    let add = ["worktree", "add", "--quiet", "--detach"];
    repo.git(&[&add[..], &[worktree.to_str().unwrap()]].concat());
    let id = TaskId::new(1).unwrap();
    let index = home.path().join("index");
    let git = TaskGit::reopen_as_it_is(id, &common_dir, &worktree, index).unwrap();
    git.apart(&home.path().join("before"), &head).unwrap();
    let own_dir = common_dir.join("worktrees/w1");
    fs::create_dir_all(own_dir.join("info")).unwrap();
    for (dir, name) in [
        (&common_dir, "info/exclude"),
        (&common_dir, "info/attributes"),
        (&common_dir, "shallow"),
        (&own_dir, PATTERNS),
        (&own_dir, "index"),
    ] {
        let path = dir.join(name);
        // Some are not there.
        let _ = fs::remove_file(&path);
        symlink("/dev/zero", &path).unwrap();
        let own = home.path().join("own");
        let why = git.apart(&own, &head).unwrap_err().to_string();
        assert!(why.ends_with("it is no file"), "{name}: {why}");
        fs::remove_dir_all(&own).unwrap();
        fs::remove_file(&path).unwrap();
    }
}

/// Git itself has to read them back, and nothing else of the repository.
#[test]
fn a_directory_apart_has_the_settings_about_files_and_none_that_names_a_program() {
    let home = TempHome::new();
    let repo = TestRepo::init(home.path().join("repo \"x\""));
    let commit = repo.write("a", "x\n").commit("a commit");
    let odd = "a \"b\\c";
    for (name, value) in [
        ("core.autocrlf", "input"),
        ("core.excludesFile", odd),
        ("merge.renameLimit", "7"),
        ("merge.default", "x"),
        ("merge.renormalize", "yes"),
        ("diff.algorithm", "patience"),
        ("core.fsmonitor", "true"),
        ("core.hooksPath", "/hooks"),
        ("filter.x.clean", "program"),
        ("merge.x.driver", "program"),
        ("include.path", "/elsewhere"),
    ] {
        repo.git(&["config", name, value]);
    }
    repo.write(".git/info/attributes", "a text\n");
    let common_dir = repo.path().join(".git");
    let own = home.path().join("own");
    share_objects(home.path(), &common_dir).unwrap();
    create_dir(&own, git(repo.path(), [""; 0]), &common_dir).unwrap();

    let get = |name: &str| git_at(&own).args(["config", name]).find().unwrap();
    let said = |value: &str| Some(format!("{value}\n").into_bytes());
    assert_eq!(get("core.autocrlf"), said("input"));
    assert_eq!(get("core.excludesFile"), said(odd));
    assert_eq!(get("merge.renameLimit"), said("7"));
    assert_eq!(get("merge.default"), said("x"));
    assert_eq!(get("merge.renormalize"), said("yes"));
    assert_eq!(get("diff.algorithm"), said("patience"));
    let list = fs::read_to_string(own.join("config")).unwrap();
    for name in ["fsmonitor", "hookspath", "filter", "driver", "include"] {
        assert!(!list.contains(name), "{list}");
    }
    let attributes = fs::read_to_string(own.join("info/attributes"));
    assert_eq!(attributes.unwrap(), "a text\n");

    // It has the objects of the repository, and what it writes is not there.
    let kind = |git: Git, object: &str| git.args(["cat-file", "-t", object]).text();
    assert_eq!(kind(git_at(&own), &commit).unwrap(), "commit\n");
    let new = File::open(own.join("HEAD")).unwrap();
    let write = ["hash-object", "-w", "--stdin"];
    let new = git_at(&own).args(write).input(new).text().unwrap();
    assert_eq!(kind(git_at(&own), new.trim()).unwrap(), "blob\n");
    kind(git(repo.path(), [""; 0]), new.trim()).unwrap_err();
}
