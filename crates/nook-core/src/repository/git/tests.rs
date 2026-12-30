use std::ffi::OsStr;
use std::fs;
use std::os::unix::ffi::OsStrExt as _;
use std::path::Path;
use std::process::Command;

use nook_test_support::{TempHome, TestRepo, write_executable};

use super::{GIT_LOCATION_VARS, Hooks, git, git_with_remote};
use crate::repository::github::repository_of;
use crate::system::environment::Environment;

/// Set in the environment of the child of the test below.
const CHILD: &str = "NOOK_GIT_OPTIONS_CHILD";

/// An agent that works on Nook runs these tests with options that change where its Git
/// pushes to, see `no_push`.
#[test]
fn the_options_of_an_agent_do_not_reach_the_repositories_of_the_tests() {
    if std::env::var_os(CHILD).is_some() {
        let home = TempHome::new();
        let repo = TestRepo::init(home.path().join("repo"));
        repo.git(&["remote", "add", "origin", "git@github.com:me/app.git"]);
        let mut plain = Command::new("git");
        plain.arg("-C").arg(repo.path());
        plain.args(["remote", "get-url", "--push", "origin"]);
        let plain = crate::system::spawn::output(&mut plain).unwrap();
        assert_eq!(String::from_utf8_lossy(&plain.stdout), "/first/\n");

        assert_eq!(repository_of(repo.path()).unwrap(), "me/app");
        let to = super::git(repo.path(), ["remote", "get-url", "--push", "origin"]);
        assert_eq!(to.text().unwrap(), "git@github.com:me/app.git\n");
        return;
    }
    let home = TempHome::new();
    let system = home.path().join("system");
    std::fs::write(&system, "[remote \"origin\"]\n\tpushurl = /first/\n").unwrap();
    let name = "the_options_of_an_agent_do_not_reach_the_repositories_of_the_tests";
    let mut child = Command::new(std::env::current_exe().unwrap());
    child
        .args([
            "--exact",
            &format!("repository::git::tests::{name}"),
            "--nocapture",
        ])
        .env(CHILD, "1")
        .env("GIT_CONFIG_NOSYSTEM", "0")
        .env("GIT_CONFIG_SYSTEM", &system)
        .env("GIT_CONFIG_COUNT", "2")
        .env("GIT_CONFIG_KEY_0", "url./nowhere/.pushInsteadOf")
        .env("GIT_CONFIG_VALUE_0", "")
        .env("GIT_CONFIG_KEY_1", "remote.origin.pushurl")
        .env("GIT_CONFIG_VALUE_1", "/nowhere/");

    let output = crate::system::spawn::output(&mut child).unwrap();

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{stdout}\n{stderr}");
    assert!(stdout.contains("1 passed"), "{stdout}\n{stderr}");
}

#[test]
fn a_failure_says_only_what_went_wrong() {
    let home = TempHome::new();
    let repo = TestRepo::init(home.path().join("repo"));
    repo.write("file", "x\n").commit("a commit");

    let failed = git(repo.path(), ["merge-base", "HEAD", "nonsense"]).text();

    assert_eq!(
        failed.unwrap_err().to_string(),
        "git merge-base HEAD nonsense failed: fatal: Not a valid object name nonsense"
    );
}

/// Git prints it although no file here may be able to have this name.
#[test]
fn a_path_keeps_every_byte() {
    let home = TempHome::new();
    let repo = TestRepo::init(home.path().join("repo"));
    let name = OsStr::from_bytes(b"it's \xff\n");
    let args = ["rev-parse", "--git-path"].map(OsStr::new);

    let path = git(repo.path(), args).args([name]).path().unwrap();

    assert_eq!(path, Path::new(".git").join(name));
}

/// The agent can write the commit graph, a cache in which Git looks up the parents of
/// a commit.
#[test]
fn commits_are_counted_without_the_cache() {
    let home = TempHome::new();
    let repo = TestRepo::init(home.path().join("repo"));
    let commit = |content: &str| repo.write("file", content).commit(content);
    let commits = [commit("base"), commit("hidden"), commit("shown")];
    repo.git(&["commit-graph", "write", "--reachable"]);
    let cache = repo.path().join(".git/objects/info/commit-graph");
    let mut bytes = fs::read(&cache).unwrap();
    // The commits are in the order of their hashes. Each has the hash of its tree and
    // then the position of its first parent.
    let mut sorted = commits.clone();
    sorted.sort();
    let position = |commit: &String| sorted.iter().position(|other| other == commit).unwrap();
    let chunks = usize::from(bytes[6]);
    let data = (0..chunks)
        .map(|chunk| &bytes[8 + 12 * chunk..][..12])
        .find(|entry| entry.starts_with(b"CDAT"))
        .map(|entry| u64::from_be_bytes(entry[4..].try_into().unwrap()))
        .unwrap();
    let parent = usize::try_from(data).unwrap() + 36 * position(&commits[2]) + 20;
    let base = u32::try_from(position(&commits[0])).unwrap();
    bytes[parent..parent + 4].copy_from_slice(&base.to_be_bytes());
    fs::remove_file(&cache).unwrap();
    fs::write(&cache, bytes).unwrap();
    let count = ["rev-list", "--count", &commits[2], "--not", &commits[0]];
    assert_eq!(repo.git(&count), "1", "the cache is used");

    assert_eq!(git(repo.path(), count).text().unwrap(), "2\n");
}

/// The agent can write the file, which names other parents for a commit.
#[test]
fn commits_are_counted_without_grafts() {
    let home = TempHome::new();
    let repo = TestRepo::init(home.path().join("repo"));
    let commit = |content: &str| repo.write("file", content).commit(content);
    let [base, _, shown] = [commit("base"), commit("hidden"), commit("shown")];
    repo.write(".git/info/grafts", format!("{shown} {base}\n"));
    let count = ["rev-list", "--count", &shown, "--not", &base];
    assert_eq!(repo.git(&count), "1", "the grafts are used");

    assert_eq!(git(repo.path(), count).text().unwrap(), "2\n");
}

#[test]
fn no_program_of_the_repository_watches_the_files() {
    let home = TempHome::new();
    let repo = TestRepo::init(home.path().join("repo"));
    repo.write("file", "x\n").commit("a commit");
    let (program, ran) = (home.path().join("watch"), home.path().join("ran"));
    write_executable(&program, &format!("#!/bin/sh\ntouch '{}'\n", ran.display()));
    repo.git(&["config", "core.fsmonitor", program.to_str().unwrap()]);

    git(repo.path(), ["status"]).text().unwrap();

    assert!(!ran.exists());
    repo.git(&["status"]);
    assert!(ran.exists(), "git alone runs it");
}

#[test]
fn the_environment_cannot_name_another_repository() {
    let home = TempHome::new();
    let repo = TestRepo::init(home.path().join("repo"));
    repo.write("file", "x\n").commit("a commit");
    let environment: Environment = GIT_LOCATION_VARS
        .map(|name| (name, "/nonexistent".to_owned()))
        .into_iter()
        .chain([("PATH", std::env::var("PATH").unwrap())])
        .collect();
    let status = ["status", "--porcelain"];
    let mut status = git_with_remote(Hooks::Off, &environment, repo.path(), status);

    let status = crate::system::spawn::output(&mut status).unwrap();

    assert_eq!(String::from_utf8_lossy(&status.stderr), "");
    assert!(status.status.success());
    assert!(status.stdout.is_empty(), "{status:?}");
}
