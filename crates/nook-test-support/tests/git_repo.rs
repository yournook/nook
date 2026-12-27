mod common;

use std::path::Path;
use std::process::Command;

use nook_test_support::{FakeGitHub, TempHome, TestRepo, git, isolate_git, write_executable};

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

/// Otherwise a test without `set_user` passes for a developer and fails in CI, which has no
/// identity.
#[test]
fn only_a_repository_with_a_user_lets_others_commit_whatever_the_developer_has() {
    let home = TempHome::new();
    let repo = TestRepo::init(home.path().join("repo"));
    repo.write("README", "hi\n").commit("init");
    let global = home.path().join("gitconfig");
    let commit = |settings: &str| {
        std::fs::write(&global, settings).unwrap();
        let mut git = Command::new("git");
        isolate_git(&mut git).env("GIT_CONFIG_GLOBAL", &global);
        for variable in ["NAME", "EMAIL"] {
            git.env_remove(format!("GIT_AUTHOR_{variable}"));
            git.env_remove(format!("GIT_COMMITTER_{variable}"));
        }
        git.arg("-C").arg(repo.path());
        git.args(["commit", "-q", "--allow-empty", "-m", "more"]);
        git.output().unwrap()
    };
    let of_developer = "[user]\n\tname = Someone\n\temail = someone@example.com\n";
    // Without an address, a machine whose name has no domain says that first.
    for settings in ["[user]\n\temail = someone@example.com\n", of_developer] {
        let refused = commit(settings);
        let error = String::from_utf8_lossy(&refused.stderr);
        assert!(!refused.status.success(), "{settings}");
        assert!(error.contains("empty ident name"), "{error}");
    }

    repo.set_user();

    for settings in ["", of_developer] {
        assert!(commit(settings).status.success());
        let author = repo.git(&["log", "-1", "--format=%an <%ae>"]);
        assert_eq!(author, "Dev <dev@example.com>");
    }
}

/// It would go on in the home after the command, also while a copy of that is made.
#[test]
fn no_commit_fetch_or_push_of_an_agent_starts_a_process_that_packs_the_repository() {
    let home = TempHome::new();
    let github = FakeGitHub::new(home.path());
    let repo = TestRepo::init(home.path().join("repo"));
    repo.write("README", "hi\n").commit("init");
    let trace = home.path().join("trace");
    // Without the settings that `git` gives to its command.
    let run = |args: &[&str]| {
        let mut git = Command::new("git");
        let git = isolate_git(&mut git).env("GIT_TRACE", &trace);
        let output = git.arg("-C").arg(repo.path()).args(args).output().unwrap();
        assert!(output.status.success(), "{args:?}: {output:?}");
    };
    let app = github.repository();
    let app = app.to_str().unwrap();
    let names = ["-c", "user.name=mika", "commit", "-q", "--allow-empty"];
    run(&[&names[..], &["-m", "more"]].concat());
    run(&["push", "-q", app, "HEAD:main"]);
    run(&["fetch", "-q", app, "main"]);

    let traced = std::fs::read_to_string(&trace).unwrap();
    assert!(traced.contains("receive-pack"), "{traced}");
    for starts in ["maintenance", "gc"] {
        let starts = format!("git {starts}");
        assert!(!traced.contains(&starts), "{traced}");
    }
    for dir in [repo.path(), &github.repository()] {
        let setting = |name: &str| git(dir, &["config", "--local", name]);
        let settings = ["maintenance.auto", "gc.auto", "receive.autogc"].map(setting);
        assert_eq!(settings, ["false", "0", "false"], "{}", dir.display());
    }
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

/// Makes the first commit without `TestRepo`, so that no other test did it before.
fn commit_with_git(dir: &Path, files: &[(&str, &str)]) -> String {
    std::fs::create_dir(dir).unwrap();
    git(dir, &["init", "-q", "-b", "main"]);
    for (name, text) in files {
        std::fs::write(dir.join(name), text).unwrap();
    }
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "-q", "-m", "init"]);
    git(dir, &["rev-parse", "HEAD"])
}

#[test]
fn the_first_commit_is_the_one_that_git_makes_of_these_files() {
    let home = TempHome::new();
    // Files that differ only in one thing must not get the commit of each other.
    for (index, files) in [
        [("a", "1\n"), ("b", "2\n")],
        [("a", "2\n"), ("b", "2\n")],
        [("a", "1\n"), ("c", "2\n")],
    ]
    .iter()
    .enumerate()
    {
        let expected = commit_with_git(&home.path().join(format!("git-{index}")), files);
        for copy in ["one", "two"] {
            let repo = TestRepo::init(home.path().join(format!("{copy}-{index}")));
            for (name, text) in files {
                repo.write(name, text);
            }
            assert_eq!(repo.commit("init"), expected, "{files:?}");
            assert_eq!(repo.git(&["rev-parse", "main"]), expected);
            assert_eq!(repo.git(&["status", "--porcelain"]), "");
        }
    }
}

#[test]
fn a_first_commit_keeps_modes_and_links() {
    let home = TempHome::new();
    let modes = |name: &str, executable: bool, target: &str| {
        let repo = TestRepo::init(home.path().join(name));
        repo.write("run", "#!/bin/sh\n");
        let mode = if executable { 0o755 } else { 0o644 };
        let mode = std::os::unix::fs::PermissionsExt::from_mode(mode);
        std::fs::set_permissions(repo.path().join("run"), mode).unwrap();
        std::os::unix::fs::symlink(target, repo.path().join("link")).unwrap();
        repo.commit("init");
        let mode = repo.git(&["ls-tree", "--format=%(objectmode)", "HEAD", "run"]);
        (mode, repo.git(&["cat-file", "blob", "HEAD:link"]))
    };

    assert_eq!(modes("a", false, "x"), ("100644".into(), "x".into()));
    assert_eq!(modes("b", true, "x"), ("100755".into(), "x".into()));
    assert_eq!(modes("c", true, "y"), ("100755".into(), "y".into()));
}

#[test]
fn a_change_of_one_repository_is_in_no_other() {
    let home = TempHome::new();
    let new = |name: &str| {
        let repo = TestRepo::init(home.path().join(name));
        repo.git(&["config", "user.name", "Dev"]);
        repo.write("README", "hi\n");
        (repo.commit("init"), repo)
    };
    let (first, one) = new("one");
    one.write("README", "hello\n");
    let second = one.commit("edit");
    one.git(&["config", "user.name", "Someone"]);
    one.git(&["tag", "only-here"]);

    let (head, two) = new("two");

    assert_eq!(head, first);
    assert_eq!(two.head(), first);
    assert_ne!(second, first);
    assert_eq!(two.git(&["config", "--get", "user.name"]), "Dev");
    assert_eq!(one.git(&["config", "--get", "user.name"]), "Someone");
    assert_eq!(two.git(&["tag"]), "");
}

#[test]
fn a_command_that_does_not_refresh_the_index_sees_no_change_after_a_first_commit() {
    let home = TempHome::new();
    // At least the second one is a copy, and the files of both exist at the same time.
    for name in ["one", "two"] {
        let repo = TestRepo::init(home.path().join(name));
        repo.write("README", "hi\n").write("src/main.rs", "\n");
        repo.commit("init");
        assert_eq!(repo.git(&["diff-files"]), "", "{name}");
    }
}

#[test]
fn a_file_that_names_the_home_is_committed_as_it_is() {
    for _ in 0..2 {
        let home = TempHome::new();
        let repo = TestRepo::init(home.path().join("repo"));
        let text = format!("command = \"{}/agent.sh\"", home.path().display());
        repo.write_nook_toml(&text);
        repo.commit("init");
        assert_eq!(repo.git(&["show", "HEAD:nook.toml"]), text);
    }
}

#[test]
fn the_second_test_only_refreshes_the_index_of_what_the_first_one_did() {
    let setup = TempHome::new();
    let shared = setup.path().join("shared");
    let all = std::env::var("PATH").unwrap();
    let real = std::env::split_paths(&all)
        .map(|dir| dir.join("git"))
        .find(|git| git.is_file())
        .unwrap();
    let only_refresh = setup.path().join("bin");
    std::fs::create_dir(&only_refresh).unwrap();
    let log = setup.path().join("log");
    let script = format!(
        "#!/bin/sh\necho \"$*\" >> '{}'\ncase \"$*\" in\n\
         *' update-index --refresh') exec '{}' \"$@\" ;;\nesac\nexit 1\n",
        log.display(),
        real.display()
    );
    write_executable(&only_refresh.join("git"), &script);
    let begin = |name: &str, path: &str| {
        let output = common::run_test_in_child("first_steps_inner", |command| {
            command
                .env("NOOK_TEST_FIRST_STEPS", setup.path().join(name))
                .env("NOOK_TEST_REPOSITORIES", &shared)
                .env("PATH", path);
        });
        common::assert_child_passed(&output);
    };
    begin("one", &all);
    begin("two", only_refresh.to_str().unwrap());
    assert_eq!(std::fs::read_to_string(&log).unwrap().lines().count(), 1);

    let kept = || {
        let entries = std::fs::read_dir(&shared).unwrap();
        // The others are the locks.
        entries
            .filter(|entry| entry.as_ref().unwrap().path().is_dir())
            .count()
    };
    // `git init`, two options, and the commit.
    assert_eq!(kept(), 4);
    // Otherwise Nook would keep the `target/` that they are in.
    let is_repository = |dir: std::fs::DirEntry| dir.path().join(".git").exists();
    assert!(!{ std::fs::read_dir(&shared).unwrap() }.any(|dir| is_repository(dir.unwrap())));

    // What no other test can use is not kept.
    let output = common::run_test_in_child("later_steps_inner", |command| {
        command
            .env("NOOK_TEST_LATER_STEPS", setup.path())
            .env("NOOK_TEST_REPOSITORIES", &shared);
    });
    common::assert_child_passed(&output);
    assert_eq!(kept(), 4);
}

fn first_steps(dir: &Path) -> TestRepo {
    let repo = TestRepo::init(dir);
    repo.set_user();
    repo.write("README", "hi\n");
    assert_eq!(repo.commit("init").len(), 40);
    repo
}

#[test]
fn first_steps_inner() {
    if let Some(dir) = std::env::var_os("NOOK_TEST_FIRST_STEPS") {
        first_steps(Path::new(&dir));
    }
}

#[test]
fn later_steps_inner() {
    let Some(dir) = std::env::var_os("NOOK_TEST_LATER_STEPS") else {
        return;
    };
    let dir = Path::new(&dir);
    let repo = first_steps(&dir.join("three"));
    repo.write("README", "hello\n");
    repo.commit("edit");
    let repo = TestRepo::init(dir.join("four"));
    repo.write("home", dir.to_str().unwrap());
    repo.commit("init");
}

#[test]
fn head_is_the_commit_that_git_says_it_is() {
    let home = TempHome::new();
    let repo = TestRepo::init(home.path().join("repo"));
    repo.write("README", "hi\n");
    let first = repo.commit("init");
    repo.write("README", "hello\n");
    let second = repo.commit("edit");
    assert_eq!(repo.head(), second);

    repo.git(&["pack-refs", "--all"]);
    assert_eq!(repo.head(), second);

    repo.git(&["checkout", "-q", "-b", "topic", &first]);
    assert_eq!(repo.head(), first);

    repo.git(&["checkout", "-q", "--detach", &second]);
    assert_eq!(repo.head(), second);
}

#[test]
fn the_origin_has_the_main_of_the_repository_without_a_push() {
    let home = TempHome::new();
    let github = FakeGitHub::new(home.path());
    let repo = TestRepo::init(home.path().join("repo"));
    repo.write("README", "hi\n");
    let head = repo.commit("init");

    github.be_origin_of(&repo);

    assert_eq!(github.branch("main"), Some(head.clone()));
    assert_eq!(repo.git(&["rev-parse", "origin/main"]), head);
    assert_eq!(repo.git(&["remote", "get-url", "origin"]), FakeGitHub::URL);
    // Fails if an object is missing.
    git(&github.repository(), &["fsck", "--strict"]);
    assert_eq!(github.pushes(), Vec::<String>::new());
    // A fetch knows where the branches go.
    let origin = github.repository();
    git(&origin, &["branch", "topic", "main"]);
    let url = format!("url.{}.insteadOf={}", origin.display(), FakeGitHub::URL);
    repo.git(&["-c", &url, "fetch", "-q", "origin"]);
    assert_eq!(repo.git(&["rev-parse", "origin/topic"]), head);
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
            // Or it would only copy what git did for another test.
            .env("NOOK_TEST_REPOSITORIES", setup.path().join("shared"))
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
