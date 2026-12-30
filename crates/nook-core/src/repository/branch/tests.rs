use std::fs;
use std::os::unix::fs::symlink;
use std::path::Path;

use nook_test_support::{TempHome, TestRepo, git};

use super::{BranchName, default_branch, resolve_branch};
use crate::Error;
use crate::records::issue::Issue;
use crate::repository::branch;

fn init_repo(dir: &Path) {
    let repo = TestRepo::init(dir);
    repo.write("README.md", "hello\n");
    repo.commit("initial commit");
}

#[test]
fn a_branch_is_not_found_only_if_there_is_none() {
    let home = TempHome::new();
    let repo = TestRepo::init(home.path().join("repo"));
    let commit = repo.write("file", "x\n").commit("one");
    let is_missing = || {
        let error = resolve_branch(repo.path(), "a/b").unwrap_err();
        let is_missing = matches!(error, Error::BranchNotFound { .. });
        (is_missing, error.to_string())
    };
    assert!(is_missing().0);
    // Nobody can have a branch of such a name, and that is as certain.
    for name in ["main/x", "a..b", "no such", "main^"] {
        let error = resolve_branch(repo.path(), name).unwrap_err();
        let is_missing = matches!(error, Error::BranchNotFound { .. });
        assert!(is_missing, "{name}: {error}");
    }
    repo.git(&["branch", "a/b"]);
    let found = resolve_branch(repo.path(), "a/b").unwrap();
    assert_eq!(found, commit);

    // A link to itself cannot be read, also by root.
    let name = repo.path().join(".git/refs/heads/a/b");
    fs::remove_file(&name).unwrap();
    symlink("b", &name).unwrap();
    let (is_gone, why) = is_missing();
    assert!(!is_gone && why.contains("show-ref"), "{why}");

    fs::remove_file(&name).unwrap();
    fs::write(&name, repo.git(&["rev-parse", "HEAD^{tree}"]) + "\n").unwrap();
    let (is_gone, why) = is_missing();
    assert!(!is_gone && why.contains("cannot read its commit"), "{why}");
}

#[test]
fn parse_accepts_a_slashed_name() {
    let home = TempHome::new();
    let repo = TestRepo::init(home.path().join("repo"));
    let branch = branch::parse(repo.path(), "feature/login").unwrap();
    assert_eq!(branch.as_str(), "feature/login");
    assert_eq!(branch.dir_name(), "feature-login");
}

#[test]
fn parse_rejects_names_git_would_not_keep() {
    let home = TempHome::new();
    let repo = TestRepo::init(home.path().join("repo"));
    for name in ["-x", "a..b", "@{-1}", "foo.lock", "", "a b"] {
        let error = branch::parse(repo.path(), name).unwrap_err();
        assert_eq!(
            error.to_string(),
            format!("{name:?} is not a valid branch name")
        );
    }
}

fn for_title(title: &str) -> String {
    let issue = Issue {
        number: 52,
        url: "https://github.com/yournook/app/issues/52".to_owned(),
        title: title.to_owned(),
        body: String::new(),
    };
    BranchName::for_issue(&issue).0
}

#[test]
fn git_accepts_the_names_from_titles() {
    let home = TempHome::new();
    let repo = TestRepo::init(home.path().join("repo"));
    for title in [
        "--force", "a..b", "x.lock", "@{-1}", "a/", "HEAD", "@", "直す",
    ] {
        let name = for_title(title);
        assert!(branch::parse(repo.path(), &name).is_ok(), "{name:?}");
    }
}

#[test]
fn default_branch_prefers_main_and_falls_back_to_master() {
    let dir = TempHome::new();
    init_repo(dir.path());
    assert_eq!(default_branch(dir.path()).unwrap(), "main");

    git(dir.path(), &["branch", "-m", "main", "master"]);
    assert_eq!(default_branch(dir.path()).unwrap(), "master");

    git(dir.path(), &["branch", "-m", "master", "trunk"]);
    assert!(matches!(
        default_branch(dir.path()),
        Err(Error::DefaultBranchNotFound)
    ));
    git(dir.path(), &["config", "init.defaultBranch", "trunk"]);
    assert_eq!(default_branch(dir.path()).unwrap(), "trunk");
}

#[test]
fn default_branch_follows_origin_head_only_when_the_local_branch_exists() {
    let dir = TempHome::new();
    init_repo(dir.path());
    git(dir.path(), &["branch", "develop"]);

    git(
        dir.path(),
        &[
            "symbolic-ref",
            "refs/remotes/origin/HEAD",
            "refs/remotes/origin/develop",
        ],
    );
    assert_eq!(default_branch(dir.path()).unwrap(), "develop");

    git(
        dir.path(),
        &[
            "symbolic-ref",
            "refs/remotes/origin/HEAD",
            "refs/remotes/origin/gone",
        ],
    );
    assert_eq!(default_branch(dir.path()).unwrap(), "main");
}
