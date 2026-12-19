//! Tests of `nook project rename`.

use std::path::Path;
use std::process::Output;

use nook_core::paths::NookDir;
use nook_core::project::Registry;
use nook_test_support::{TempHome, TestRepo};

fn nook(home: &TempHome, dir: &Path, args: &[&str]) -> Output {
    home.command(env!("CARGO_BIN_EXE_nook"))
        .args(args)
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
    assert!(!output.status.success(), "nook should fail");
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn repo(home: &TempHome, name: &str) -> TestRepo {
    let repo = TestRepo::init(home.path().join(name));
    repo.write("README", "hi").commit("init");
    repo
}

/// The internal and the display name of every registered project.
fn names(home: &TempHome) -> Vec<(String, String)> {
    Registry::load(&NookDir::new(home.nook_dir()))
        .expect("the registry should load")
        .projects()
        .map(|project| (project.name.to_string(), project.display_name.to_string()))
        .collect()
}

#[test]
fn it_changes_the_display_name_and_keeps_the_internal_name() {
    let home = TempHome::new();
    let repo = repo(&home, "repo");
    home.register_project("app", repo.path());
    repo.write("src/lib.rs", "");

    let stdout = succeed(&nook(
        &home,
        &repo.path().join("src"),
        &["project", "rename", "Shop API"],
    ));

    assert_eq!(stdout, "renamed the project \"app\" to \"Shop API\"\n");
    assert_eq!(names(&home), [("app".to_owned(), "Shop API".to_owned())]);

    let stdout = succeed(&nook(&home, repo.path(), &["project", "rename", "Shop"]));
    assert_eq!(stdout, "renamed the project \"Shop API\" to \"Shop\"\n");
    assert_eq!(names(&home), [("app".to_owned(), "Shop".to_owned())]);
}

#[test]
fn a_name_that_another_project_has_is_followed_by_the_folder() {
    let home = TempHome::new();
    let first = repo(&home, "one");
    let second = repo(&home, "two");
    home.register_project("first", first.path());
    home.register_project("second", second.path());
    succeed(&nook(&home, first.path(), &["project", "rename", "Shop"]));

    let stdout = succeed(&nook(&home, second.path(), &["project", "rename", "Shop"]));

    assert_eq!(
        stdout,
        format!(
            "renamed the project \"second\" to \"Shop ({})\"\n",
            second.path().display()
        )
    );
}

#[test]
fn a_name_that_is_not_valid_changes_nothing() {
    let home = TempHome::new();
    let repo = repo(&home, "repo");
    home.register_project("app", repo.path());

    for name in ["", " ", "a\nb"] {
        fail(&nook(&home, repo.path(), &["project", "rename", name]));
    }

    assert_eq!(names(&home), [("app".to_owned(), "app".to_owned())]);
}

#[test]
fn an_unregistered_repository_is_told_to_run_init() {
    let home = TempHome::new();
    let repo = repo(&home, "repo");

    let stderr = fail(&nook(&home, repo.path(), &["project", "rename", "Shop"]));

    assert!(stderr.contains("run `nook init` in it"), "{stderr}");
    assert!(!home.nook_dir().join("projects.toml").exists());
}

#[test]
fn a_name_cannot_change_the_direction_of_the_text_around_it() {
    let home = TempHome::new();
    let repo = repo(&home, "repo");
    home.register_project("app", repo.path());

    let stdout = succeed(&nook(
        &home,
        repo.path(),
        &["project", "rename", "Shop\u{202e}API"],
    ));

    assert_eq!(
        stdout,
        "renamed the project \"app\" to \"Shop\\u{202e}API\"\n"
    );
}
