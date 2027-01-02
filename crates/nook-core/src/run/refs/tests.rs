use nook_test_support::{TempHome, TestRepo};

use super::GitSettings;
use crate::repository::task_git::TaskGit;

#[test]
fn a_changed_setting_is_named_unless_it_only_says_when_git_cleans_up() {
    let home = TempHome::new();
    let repo = TestRepo::init(home.path().join("repo"));
    repo.write("code", "x");
    repo.commit("init");
    let git = TaskGit::open(repo.path(), home.path().join("index")).unwrap();
    let before = GitSettings::read(&git).unwrap();
    repo.git(&["config", "gc.auto", "0"]);
    before.ensure_unchanged(&git).unwrap();
    repo.git(&["config", "core.hooksPath", "/mine"]);
    let error = before.ensure_unchanged(&git).unwrap_err().to_string();
    let says = "Git settings changed since the agent started: ";
    assert!(error.starts_with(says), "{error}");
    assert!(error.to_lowercase().contains("core.hookspath"), "{error}");
    assert!(!error.contains("gc.auto"), "{error}");
}

#[test]
fn a_repository_can_have_no_hooks_but_hooks_that_cannot_be_read_are_an_error() {
    let home = TempHome::new();
    let repo = TestRepo::init(home.path().join("repo"));
    repo.write("code", "x").commit("init");
    let git = TaskGit::open(repo.path(), home.path().join("index")).unwrap();
    let hooks = repo.path().join(".git/hooks");
    if hooks.exists() {
        std::fs::remove_dir_all(&hooks).unwrap();
    }
    GitSettings::read(&git).unwrap();
    std::fs::write(&hooks, "a file").unwrap();
    let error = GitSettings::read(&git).unwrap_err().to_string();
    assert!(error.contains(&hooks.display().to_string()), "{error}");
}
