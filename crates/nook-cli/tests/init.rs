//! Tests of `nook init`.

use std::path::Path;
use std::process::Output;

use nook_core::config;
use nook_core::paths::NookDir;
use nook_core::project::Registry;
use nook_test_support::{TempHome, TestRepo};

fn init(home: &TempHome, dir: &Path, name: &str) -> Output {
    home.command(env!("CARGO_BIN_EXE_nook"))
        .args(["init", name])
        .current_dir(dir)
        .output()
        .expect("nook should run")
}

#[track_caller]
fn succeed(output: &Output) -> String {
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{stderr}");
    String::from_utf8_lossy(&output.stdout).into_owned()
}

#[track_caller]
fn fail(output: &Output) -> String {
    assert!(!output.status.success(), "nook init should fail");
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn repo(home: &TempHome, name: &str) -> TestRepo {
    let repo = TestRepo::init(home.path().join(name));
    repo.write("README", "hi").commit("init");
    repo
}

/// Every registered project as its name and Git directory.
fn projects(home: &TempHome) -> Vec<(String, String)> {
    Registry::load(&NookDir::new(home.nook_dir()))
        .expect("the registry should load")
        .projects()
        .map(|project| {
            (
                project.name.to_string(),
                project.git_dir.display().to_string(),
            )
        })
        .collect()
}

fn entry(name: &str, repo: &TestRepo) -> (String, String) {
    (
        name.to_owned(),
        repo.path().join(".git").display().to_string(),
    )
}

#[test]
fn registers_the_repository_and_creates_a_template() {
    let home = TempHome::new();
    let repo = repo(&home, "repo");

    let stdout = succeed(&init(&home, repo.path(), "demo"));
    assert!(
        stdout.contains("commit it to the default branch"),
        "{stdout}"
    );
    assert!(repo.path().join("nook.toml").is_file());
    assert_eq!(projects(&home), [entry("demo", &repo)]);
}

#[test]
fn the_template_is_a_valid_config_once_committed() {
    let home = TempHome::new();
    let repo = repo(&home, "repo");
    succeed(&init(&home, repo.path(), "demo"));
    repo.commit("add nook.toml");

    let config = config::load(repo.path(), "main")
        .expect("the template should be valid")
        .config;
    let checks: Vec<&str> = config
        .checks
        .iter()
        .map(|check| check.command.as_str())
        .collect();
    assert_eq!(checks, ["cargo test", "cargo clippy -- -D warnings"]);
    // After `--`, a prompt that starts with a dash is not read as an option.
    assert!(
        config
            .agent
            .args
            .ends_with(&["--", "{prompt}"].map(str::to_owned)),
        "{:?}",
        config.agent.args
    );
}

#[test]
fn an_existing_config_is_not_changed() {
    let home = TempHome::new();
    let repo = repo(&home, "repo");
    let contents = b"# mine, not even valid \xff\r\n";
    repo.write("nook.toml", contents);

    succeed(&init(&home, repo.path(), "demo"));
    let after = std::fs::read(repo.path().join("nook.toml")).expect("nook.toml should be read");
    assert_eq!(after, contents);
    assert_eq!(projects(&home), [entry("demo", &repo)]);
}

#[test]
fn a_second_run_names_the_existing_project() {
    let home = TempHome::new();
    let repo = repo(&home, "repo");
    succeed(&init(&home, repo.path(), "demo"));

    let stdout = succeed(&init(&home, repo.path(), "demo"));
    assert!(
        stdout.contains("already registered as the project \"demo\""),
        "{stdout}"
    );
    assert_eq!(projects(&home), [entry("demo", &repo)]);
}

#[test]
fn a_second_run_creates_a_missing_config() {
    let home = TempHome::new();
    let repo = repo(&home, "repo");
    succeed(&init(&home, repo.path(), "demo"));
    repo.delete("nook.toml");

    succeed(&init(&home, repo.path(), "demo"));
    assert!(repo.path().join("nook.toml").is_file());
}

#[test]
fn another_name_for_a_registered_repository_is_rejected() {
    let home = TempHome::new();
    let repo = repo(&home, "repo");
    succeed(&init(&home, repo.path(), "demo"));

    let stderr = fail(&init(&home, repo.path(), "other"));
    assert!(
        stderr.contains("already registered as the project \"demo\""),
        "{stderr}"
    );
    assert_eq!(projects(&home), [entry("demo", &repo)]);
}

#[test]
fn a_name_taken_by_another_repository_is_rejected() {
    let home = TempHome::new();
    let first = repo(&home, "first");
    let second = repo(&home, "second");
    succeed(&init(&home, first.path(), "demo"));

    let stderr = fail(&init(&home, second.path(), "demo"));
    assert!(
        stderr.contains("a project named \"demo\" is already registered for"),
        "{stderr}"
    );
    assert!(stderr.contains(&entry("demo", &first).1), "{stderr}");
    assert!(!second.path().join("nook.toml").exists());
    assert_eq!(projects(&home), [entry("demo", &first)]);
}

#[test]
fn outside_a_repository_it_fails() {
    let home = TempHome::new();
    let plain = home.path().join("plain");
    std::fs::create_dir(&plain).expect("the directory should be created");

    let stderr = fail(&init(&home, &plain, "demo"));
    assert!(stderr.contains("is not in a Git repository"), "{stderr}");
    assert!(!plain.join("nook.toml").exists());
    assert_eq!(projects(&home), []);
}

#[test]
fn in_a_subdirectory_the_template_goes_to_the_root() {
    let home = TempHome::new();
    let repo = repo(&home, "repo");
    repo.write("src/lib.rs", "");

    succeed(&init(&home, &repo.path().join("src"), "demo"));
    assert!(repo.path().join("nook.toml").is_file());
    assert!(!repo.path().join("src/nook.toml").exists());
}

#[test]
fn inside_the_git_directory_nothing_is_registered() {
    let home = TempHome::new();
    let repo = repo(&home, "repo");

    let stderr = fail(&init(&home, &repo.path().join(".git"), "demo"));
    assert!(stderr.contains("must be run in a work tree"), "{stderr}");
    assert_eq!(projects(&home), []);
}
