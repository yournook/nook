mod common;

use std::path::Path;

use nook_test_support::{TempHome, TestRepo};

/// Builds a repository with several commits and a branch, and returns the
/// hash of its last commit.
fn build_repo(dir: &Path) -> String {
    let repo = TestRepo::init(dir);
    repo.write_nook_toml("[[agent]]\nname = \"fake\"\ncommand = \"fake\"\n");
    repo.commit("add nook.toml");
    repo.write("src/main.rs", "fn main() {}\n")
        .write("README", "hi\n");
    repo.commit("add sources");
    repo.branch("feature");
    repo.write("README", "hello\n").delete("src/main.rs");
    repo.commit("edit and delete")
}

#[test]
fn repositories_built_with_the_same_steps_have_the_same_commit_hashes() {
    let first = TempHome::new();
    let second = TempHome::new();
    let one = build_repo(&first.path().join("repo"));
    let two = build_repo(&second.path().join("repo"));
    assert_eq!(one, two);
    assert_eq!(one.len(), 40, "{one}");
}

#[test]
fn repository_uses_main_and_the_fixed_identity() {
    let home = TempHome::new();
    let repo = TestRepo::init(home.path().join("repo"));
    repo.write("README", "hi\n");
    let head = repo.commit("init");

    assert_eq!(repo.git(&["branch", "--show-current"]), "main");
    assert_eq!(head, repo.head());
    assert_eq!(
        repo.git(&["log", "-1", "--format=%an <%ae> %cn <%ce> %aI %cI"]),
        "Nook Test <test@example.com> Nook Test <test@example.com> \
         2026-01-01T00:00:00Z 2026-01-01T00:00:00Z"
    );
}

#[test]
fn branch_points_at_the_current_commit() {
    let home = TempHome::new();
    let repo = TestRepo::init(home.path().join("repo"));
    repo.write("README", "hi\n");
    let head = repo.commit("init");
    repo.branch("topic");
    assert_eq!(repo.git(&["rev-parse", "topic"]), head);
    assert_eq!(repo.git(&["branch", "--show-current"]), "main");
}

#[test]
fn a_developers_global_git_config_does_not_affect_repositories() {
    let home = TempHome::new();
    let expected = build_repo(&home.path().join("reference"));

    let setup = TempHome::new();
    let hooks = setup.path().join("hooks");
    let template = setup.path().join("template");
    for dir in [&hooks, &template.join("hooks")] {
        std::fs::create_dir_all(dir).unwrap();
        for name in ["pre-commit", "commit-msg"] {
            let hook = dir.join(name);
            std::fs::write(&hook, "#!/bin/sh\nexit 1\n").unwrap();
            std::fs::set_permissions(&hook, std::os::unix::fs::PermissionsExt::from_mode(0o755))
                .unwrap();
        }
    }
    let config = format!(
        "[commit]\n\tgpgsign = true\n[gpg]\n\tprogram = false\n[init]\n\ttemplateDir = {}\n\
         [core]\n\thooksPath = {}\n[user]\n\tname = Someone Else\n\temail = else@example.com\n",
        template.display(),
        hooks.display()
    );
    let global = setup.path().join("gitconfig");
    std::fs::write(&global, &config).unwrap();
    let user_home = setup.path().join("user-home");
    std::fs::create_dir_all(&user_home).unwrap();
    std::fs::write(user_home.join(".gitconfig"), &config).unwrap();

    let output = common::run_test_in_child("polluted_environment_inner", |command| {
        command
            .env("NOOK_TEST_POLLUTED", "1")
            .env("NOOK_TEST_EXPECTED_HASH", &expected)
            .env("NOOK_TEST_SCRATCH", setup.path().join("scratch"))
            .env("GIT_CONFIG_GLOBAL", &global)
            .env("GIT_TEMPLATE_DIR", &template)
            .env("GIT_AUTHOR_NAME", "Someone Else")
            .env("GIT_COMMITTER_DATE", "2001-02-03T04:05:06Z")
            .env("HOME", &user_home);
    });
    common::assert_child_passed(&output);
}

#[test]
fn polluted_environment_inner() {
    let Some(scratch) = std::env::var_os("NOOK_TEST_SCRATCH") else {
        return;
    };
    let expected = std::env::var("NOOK_TEST_EXPECTED_HASH").unwrap();
    let repo_dir = Path::new(&scratch).join("repo");

    let hash = build_repo(&repo_dir);

    assert!(!repo_dir.join(".git/hooks/pre-commit").exists());
    assert!(!repo_dir.join(".git/hooks/commit-msg").exists());
    assert_eq!(hash, expected);
}
