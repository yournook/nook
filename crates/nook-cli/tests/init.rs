//! Tests of `nook init`.

mod common;

use std::path::Path;
use std::process::Output;

use common::StopDaemon;
use nook_core::config;
use nook_core::paths::NookDir;
use nook_core::project::{Project, Registry};
use nook_test_support::{TempHome, TestRepo, git};
use serde_json::Value;

/// `nook init` with `args`, in `dir`.
fn init(home: &TempHome, dir: &Path, args: &[&str]) -> Output {
    run_nook(home, dir, &[&["init"], args].concat())
}

fn run_nook(home: &TempHome, dir: &Path, args: &[&str]) -> Output {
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
    assert!(!output.status.success(), "nook init should fail");
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn repo(home: &TempHome, name: &str) -> TestRepo {
    let repo = TestRepo::init(home.path().join(name));
    repo.write("README", "hi").commit("init");
    repo
}

/// Every registered project, ordered by internal name.
fn projects(home: &TempHome) -> Vec<Project> {
    Registry::load(&NookDir::new(home.nook_dir()))
        .expect("the registry should load")
        .projects()
        .collect()
}

/// The only registered project.
#[track_caller]
fn only_project(home: &TempHome) -> Project {
    let mut projects = projects(home);
    assert_eq!(projects.len(), 1, "{projects:?}");
    projects.remove(0)
}

fn registry_bytes(home: &TempHome) -> Vec<u8> {
    std::fs::read(home.nook_dir().join("projects.toml")).expect("the registry should be read")
}

/// Asserts that `name` is `base`, a `-`, and four lowercase letters or digits.
#[track_caller]
fn assert_internal_name(name: &str, base: &str) {
    let suffix = name
        .strip_prefix(base)
        .and_then(|rest| rest.strip_prefix('-'))
        .unwrap_or_else(|| panic!("{name:?} should start with {base:?}-"));
    assert!(
        suffix.len() == 4
            && suffix
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit()),
        "{name:?}"
    );
    assert!(name.len() <= 64, "{name:?}");
}

#[test]
fn registers_the_repository_under_the_name_of_its_folder() {
    let home = TempHome::new();
    let repo = repo(&home, "repo");

    let stdout = succeed(&init(&home, repo.path(), &[]));

    let project = only_project(&home);
    assert_internal_name(project.name.as_str(), "repo");
    assert_eq!(project.display_name.as_str(), "repo");
    assert_eq!(project.git_dir, repo.path().join(".git"));
    assert!(
        stdout.starts_with(&format!(
            "registered {} as the project \"repo\"\n",
            repo.path().join(".git").display()
        )),
        "{stdout}"
    );
    assert!(
        stdout.contains("commit it to the default branch"),
        "{stdout}"
    );
    assert!(repo.path().join("nook.toml").is_file());
}

#[test]
fn the_name_of_the_folder_cannot_control_the_terminal() {
    let home = TempHome::new();
    let repo = repo(&home, "a\u{202e}b");

    let created = succeed(&init(&home, repo.path(), &["Shop"]));
    let kept = succeed(&init(&home, repo.path(), &[]));

    assert!(created.contains("a\\u{202e}b/nook.toml\n"), "{created}");
    assert!(kept.ends_with("a\\u{202e}b/nook.toml\n"), "{kept}");
}

#[test]
fn a_name_that_is_given_is_the_name_on_the_screen_only() {
    let home = TempHome::new();
    let repo = repo(&home, "repo");

    let stdout = succeed(&init(&home, repo.path(), &["Shop API"]));

    let project = only_project(&home);
    assert_internal_name(project.name.as_str(), "repo");
    assert_eq!(project.display_name.as_str(), "Shop API");
    assert!(stdout.contains("as the project \"Shop API\"\n"), "{stdout}");
}

#[test]
fn two_repositories_with_the_same_folder_name_get_data_directories_of_their_own() {
    let home = TempHome::new();
    let first = repo(&home, "one/api");
    let second = repo(&home, "two/api");
    succeed(&init(&home, first.path(), &[]));
    succeed(&init(&home, second.path(), &[]));

    let projects = projects(&home);
    assert_eq!(projects.len(), 2, "{projects:?}");
    for project in &projects {
        assert_internal_name(project.name.as_str(), "api");
        assert_eq!(project.display_name.as_str(), "api");
    }
    let nook = NookDir::new(home.nook_dir());
    assert_ne!(projects[0].name, projects[1].name);
    assert_ne!(
        nook.database(&projects[0].name),
        nook.database(&projects[1].name)
    );
    assert_ne!(
        nook.worktrees(&projects[0].name),
        nook.worktrees(&projects[1].name)
    );
    // Each repository finds its own project, and both are shown as `api`.
    let _stop = StopDaemon(&home);
    for repo in [&first, &second] {
        let output = run_nook(&home, repo.path(), &["status", "--json"]);
        let json: Value = serde_json::from_slice(&output.stdout).expect("the output is JSON");
        let own = projects
            .iter()
            .find(|project| project.git_dir == repo.path().join(".git"))
            .expect("the repository is registered");
        assert_eq!(json["project"], own.name.as_str());
        assert_eq!(json["project_name"], "api");
    }
}

#[test]
fn folders_with_spaces_capitals_japanese_or_a_long_name_get_valid_internal_names() {
    let home = TempHome::new();
    let long = "a".repeat(80);
    let long_japanese = "あ".repeat(30);
    let japanese_then_ascii = format!("日本語{}", "x".repeat(70));
    let cases = [
        ("My Project", "my-project"),
        ("SHOP  API", "shop-api"),
        ("日本語", "project"),
        (long.as_str(), &long[..59]),
        (long_japanese.as_str(), "project"),
        (japanese_then_ascii.as_str(), &"x".repeat(59)),
    ];
    for (folder, _) in cases {
        let repo = repo(&home, folder);
        succeed(&init(&home, repo.path(), &[]));
    }

    let projects = projects(&home);
    assert_eq!(projects.len(), cases.len(), "{projects:?}");
    for (folder, base) in cases {
        let git_dir = home.path().join(folder).join(".git");
        let project = projects
            .iter()
            .find(|project| project.git_dir == git_dir)
            .unwrap_or_else(|| panic!("{folder:?} is not registered"));
        assert_internal_name(project.name.as_str(), base);
        assert_eq!(project.display_name.as_str(), folder);
    }
}

#[test]
fn a_linked_worktree_registers_the_main_folder() {
    let home = TempHome::new();
    let repo = repo(&home, "shop");
    let worktree = home.path().join("elsewhere");
    git(
        repo.path(),
        &[
            "worktree",
            "add",
            "-b",
            "task",
            worktree.to_str().expect("UTF-8"),
        ],
    );

    succeed(&init(&home, &worktree, &[]));

    let project = only_project(&home);
    assert_internal_name(project.name.as_str(), "shop");
    assert_eq!(project.display_name.as_str(), "shop");
    assert_eq!(project.git_dir, repo.path().join(".git"));
    assert!(worktree.join("nook.toml").is_file());
}

#[test]
fn the_template_is_a_valid_config_once_committed() {
    let home = TempHome::new();
    let repo = repo(&home, "repo");
    succeed(&init(&home, repo.path(), &[]));
    repo.commit("add nook.toml");

    let config = config::load(&NookDir::new(home.nook_dir()), repo.path(), "main")
        .expect("the template should be valid")
        .config;
    let checks: Vec<&str> = config
        .gates
        .iter()
        .map(|check| check.command.as_str())
        .collect();
    assert_eq!(checks, ["cargo test", "cargo clippy -- -D warnings"]);
    // After `--`, a prompt that starts with a dash is not read as an option.
    assert!(
        config.agents[0]
            .args
            .ends_with(&["--", "{prompt}"].map(str::to_owned)),
        "{:?}",
        config.agents[0].args
    );
}

const AGENT: &str = "[[agent]]\nname = \"a\"\ncommand = \"a\"\n";
const GATE: &str = "[[gate]]\nname = \"g\"\ncommand = \"g\"\n";

fn write_home_config(home: &TempHome, text: &str) {
    std::fs::create_dir_all(home.nook_dir()).expect("the directory should be created");
    std::fs::write(home.nook_dir().join("nook.toml"), text).expect("the file should be written");
}

#[test]
fn the_template_is_left_out_only_if_the_home_config_has_an_agent_and_a_gate() {
    for (text, created) in [
        (format!("{AGENT}{GATE}"), false),
        (AGENT.to_owned(), true),
        (GATE.to_owned(), true),
    ] {
        let home = TempHome::new();
        let repo = repo(&home, "repo");
        write_home_config(&home, &text);

        let stdout = succeed(&init(&home, repo.path(), &[]));

        assert_eq!(repo.path().join("nook.toml").exists(), created, "{stdout}");
        assert_eq!(
            stdout.contains("created no nook.toml"),
            !created,
            "{stdout}"
        );
        assert_eq!(only_project(&home).git_dir, repo.path().join(".git"));
    }
}

#[test]
fn an_agent_that_runs_claude_without_a_kind_is_told_what_to_add() {
    let home = TempHome::new();
    let repo = repo(&home, "repo");
    let agent = "[[agent]]\nname = \"main\"\ncommand = \"claude\"\n";
    repo.write_nook_toml(agent);

    let stdout = succeed(&init(&home, repo.path(), &[]));
    let hint = "the agent \"main\" runs \"claude\" and has no `kind`: if that is Claude Code, add \
                kind = \"claude-code\" to its [[agent]] in the nook.toml of the repository, and \
                commit it to the default branch\n";
    assert!(stdout.ends_with(hint), "{stdout}");

    // The file is read as it is now, before the commit.
    repo.write_nook_toml(&format!("{agent}kind = \"claude-code\"\n"));
    let stdout = succeed(&init(&home, repo.path(), &[]));
    assert!(!stdout.contains("kind"), "{stdout}");
}

#[test]
fn a_broken_home_config_is_reported_before_anything_is_registered() {
    let home = TempHome::new();
    let repo = repo(&home, "repo");
    write_home_config(&home, "max_parallel = 0\n");

    let stderr = fail(&init(&home, repo.path(), &[]));

    assert!(stderr.contains("~/.nook/nook.toml"), "{stderr}");
    assert!(stderr.contains("max_parallel: "), "{stderr}");
    assert_eq!(projects(&home), []);
    assert!(!repo.path().join("nook.toml").exists());
}

#[test]
fn an_existing_config_is_not_changed() {
    let home = TempHome::new();
    let repo = repo(&home, "repo");
    let contents = b"# mine, not even valid \xff\r\n";
    repo.write("nook.toml", contents);

    succeed(&init(&home, repo.path(), &[]));
    let after = std::fs::read(repo.path().join("nook.toml")).expect("nook.toml should be read");
    assert_eq!(after, contents);
    assert_eq!(only_project(&home).git_dir, repo.path().join(".git"));
}

#[test]
fn a_second_run_says_so_and_changes_nothing() {
    let home = TempHome::new();
    let repo = repo(&home, "repo");
    succeed(&init(&home, repo.path(), &["Shop API"]));
    let before = registry_bytes(&home);
    let message = format!(
        "{} is already registered as the project \"Shop API\"\n",
        repo.path().join(".git").display()
    );

    for args in [&[][..], &["Shop API"][..]] {
        let stdout = succeed(&init(&home, repo.path(), args));
        assert!(stdout.starts_with(&message), "{stdout}");
        assert_eq!(registry_bytes(&home), before);
    }
    // From a subdirectory too.
    repo.write("src/lib.rs", "");
    let stdout = succeed(&init(&home, &repo.path().join("src"), &[]));
    assert!(stdout.starts_with(&message), "{stdout}");
    assert_eq!(registry_bytes(&home), before);
}

#[test]
fn a_second_run_creates_a_missing_config() {
    let home = TempHome::new();
    let repo = repo(&home, "repo");
    succeed(&init(&home, repo.path(), &[]));
    repo.delete("nook.toml");

    succeed(&init(&home, repo.path(), &[]));
    assert!(repo.path().join("nook.toml").is_file());
}

#[test]
fn another_name_for_a_registered_repository_is_rejected() {
    let home = TempHome::new();
    let repo = repo(&home, "repo");
    succeed(&init(&home, repo.path(), &["Shop API"]));
    let before = registry_bytes(&home);

    let stderr = fail(&init(&home, repo.path(), &["Other"]));
    assert!(
        stderr.contains("already registered as the project \"Shop API\""),
        "{stderr}"
    );
    assert!(stderr.contains("nook project rename"), "{stderr}");
    assert_eq!(registry_bytes(&home), before);
}

#[test]
fn a_registry_from_before_display_names_is_read_and_left_alone() {
    let home = TempHome::new();
    let repo = repo(&home, "repo");
    home.register_project("app", repo.path());
    let before = registry_bytes(&home);

    let stdout = succeed(&init(&home, repo.path(), &[]));
    assert!(
        stdout.starts_with(&format!(
            "{} is already registered as the project \"app\"\n",
            repo.path().join(".git").display()
        )),
        "{stdout}"
    );
    assert_eq!(registry_bytes(&home), before);
    let project = only_project(&home);
    assert_eq!(project.name.as_str(), "app");
    assert_eq!(project.display_name.as_str(), "app");
}

#[test]
fn a_name_that_is_not_valid_is_rejected_before_anything_is_registered() {
    let home = TempHome::new();
    let repo = repo(&home, "repo");

    for (name, reason) in [
        ("", "it is blank"),
        ("   ", "it is blank"),
        ("a\nb", "it contains a control character"),
    ] {
        let stderr = fail(&init(&home, repo.path(), &[name]));
        assert!(stderr.contains(reason), "{name:?}: {stderr}");
    }
    assert_eq!(projects(&home), []);
    assert!(!repo.path().join("nook.toml").exists());
}

#[test]
fn outside_a_repository_it_fails() {
    let home = TempHome::new();
    let plain = home.path().join("plain");
    std::fs::create_dir(&plain).expect("the directory should be created");

    let stderr = fail(&init(&home, &plain, &[]));
    assert!(stderr.contains("is not in a Git repository"), "{stderr}");
    assert!(!plain.join("nook.toml").exists());
    assert_eq!(projects(&home), []);
}

#[test]
fn in_a_subdirectory_the_template_goes_to_the_root() {
    let home = TempHome::new();
    let repo = repo(&home, "repo");
    repo.write("src/lib.rs", "");

    succeed(&init(&home, &repo.path().join("src"), &[]));
    assert!(repo.path().join("nook.toml").is_file());
    assert!(!repo.path().join("src/nook.toml").exists());
}

#[test]
fn inside_the_git_directory_nothing_is_registered() {
    let home = TempHome::new();
    let repo = repo(&home, "repo");

    let stderr = fail(&init(&home, &repo.path().join(".git"), &[]));
    assert!(stderr.contains("must be run in a work tree"), "{stderr}");
    assert_eq!(projects(&home), []);
}
