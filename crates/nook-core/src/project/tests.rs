use std::cell::RefCell;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::Path;

use nook_test_support::{TempHome, TestRepo, git};

use super::{
    DisplayName, Project, ProjectName, Registration, Registry, find_repository, internal_name_base,
    register, register_with, relocate, rename, unregister,
};
use crate::Error;
use crate::error::describe;
use crate::lock::ProjectLock;
use crate::paths::NookDir;

fn init_repo(dir: &Path) {
    let repo = TestRepo::init(dir);
    repo.write("README", "hi");
    repo.commit("init");
}

fn add_worktree(repo: &Path, worktree: &Path) {
    git(
        repo,
        &["worktree", "add", "-b", "task", worktree.to_str().unwrap()],
    );
}

fn name(name: &str) -> ProjectName {
    name.parse().unwrap()
}

fn display(name: &str) -> DisplayName {
    name.parse().unwrap()
}

/// Registers `dir` and returns the project that was added.
#[track_caller]
fn added(nook: &NookDir, dir: &Path, display_name: Option<&str>) -> Project {
    match register(nook, dir, display_name.map(display)).unwrap() {
        Registration::Added(project) => project,
        other => panic!("{other:?}"),
    }
}

/// Asserts that `name` is `base`, `-` and four lowercase letters or digits.
#[track_caller]
fn assert_name(name: &ProjectName, base: &str) {
    let name = name.as_str();
    let suffix = name
        .strip_prefix(base)
        .and_then(|rest| rest.strip_prefix('-'))
        .unwrap_or_else(|| panic!("{name:?} does not start with {base:?}-"));
    assert!(
        suffix.len() == 4
            && suffix
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit()),
        "{name:?}"
    );
}

#[test]
fn valid_names_are_accepted() {
    for valid in ["a", "my-app", "app_2", "v1.0", "0day", &"a".repeat(64)] {
        assert!(valid.parse::<ProjectName>().is_ok(), "{valid:?}");
    }
}

#[test]
fn invalid_names_are_rejected() {
    for invalid in [
        "",
        ".",
        "..",
        ".hidden",
        "-x",
        "_x",
        "App",
        "a/b",
        "a b",
        "名前",
        &"a".repeat(65),
    ] {
        let message = invalid.parse::<ProjectName>().unwrap_err().to_string();
        assert!(
            message.starts_with(&format!("invalid project name {invalid:?}: ")),
            "{message}"
        );
    }
}

#[test]
fn display_names_may_hold_anything_but_control_characters() {
    for valid in ["Shop API", " padded ", "名前", "a/b", "App.v2 (old)", "x"] {
        assert_eq!(valid.parse::<DisplayName>().unwrap().as_str(), valid);
    }
    for (invalid, reason) in [
        ("", "it is blank"),
        ("  \t ", "it is blank"),
        ("\u{3000}", "it is blank"),
        ("a\nb", "it contains a control character"),
        ("a\u{1b}[31m", "it contains a control character"),
        ("\u{7f}x", "it contains a control character"),
    ] {
        assert_eq!(
            invalid.parse::<DisplayName>().unwrap_err().to_string(),
            format!("invalid project name {invalid:?}: {reason}")
        );
    }
    assert_eq!(DisplayName::from(&name("app-k3x9")).as_str(), "app-k3x9");
}

#[test]
fn a_display_name_made_from_a_folder_is_always_valid() {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;

    for (folder, expected) in [
        (OsStr::new("My App"), "My App"),
        (OsStr::new("日本語"), "日本語"),
        (OsStr::new("a\nb"), "a\u{FFFD}b"),
        (OsStr::from_bytes(b"caf\xe9"), "caf\u{FFFD}"),
        (OsStr::new("  "), "project"),
        (OsStr::new(""), "project"),
    ] {
        assert_eq!(DisplayName::from_folder(folder).as_str(), expected);
    }
}

#[test]
fn internal_names_are_made_from_the_folder() {
    let long = "a".repeat(100);
    let long_with_dash = format!("{}-b", "a".repeat(58));
    for (folder, expected) in [
        ("api", "api"),
        ("My App", "my-app"),
        ("SHOP  API", "shop-api"),
        ("a - b", "a---b"),
        ("a\u{e9}b\u{e9}\u{e9}c", "a-b-c"),
        ("my_app.v2", "my_app.v2"),
        (".hidden", "hidden"),
        ("-_-x", "x"),
        ("x--", "x"),
        ("x _ ", "x"),
        ("日本語", "project"),
        ("日本語app", "app"),
        ("", "project"),
        ("...", "project"),
        (long.as_str(), &long[..59]),
        // The cut ends in `-`, which is stripped.
        (long_with_dash.as_str(), &long_with_dash[..58]),
    ] {
        assert_eq!(internal_name_base(folder), expected, "{folder:?}");
    }
    for folder in ["x".repeat(500), "あ".repeat(100), "a b".repeat(40)] {
        let name = format!("{}-zzzz", internal_name_base(&folder));
        assert!(name.parse::<ProjectName>().is_ok(), "{name}");
    }
}

#[test]
fn registered_projects_are_found_by_name_git_dir_and_subdirectory() {
    let temp = TempHome::new();
    let nook = NookDir::new(temp.nook_dir());
    let repo = temp.path().join("repo");
    init_repo(&repo);
    std::fs::create_dir(repo.join("src")).unwrap();

    let project = added(&nook, &repo.join("src"), None);
    assert_eq!(project.git_dir, repo.join(".git").canonicalize().unwrap());
    assert_name(&project.name, "repo");
    assert_eq!(project.display_name, display("repo"));

    let registry = Registry::load(&nook).unwrap();
    assert_eq!(registry.find_by_name(&project.name).unwrap(), project);
    assert_eq!(
        registry.find_by_git_dir(&project.git_dir),
        Some(project.clone())
    );
    assert_eq!(registry.resolve(&repo.join("src")).unwrap(), project);
    assert_eq!(registry.resolve(&repo.join(".git")).unwrap(), project);
    assert!(matches!(
        registry.find_by_name(&name("other")),
        Err(Error::ProjectNotFound { .. })
    ));
}

#[test]
fn a_display_name_that_is_given_is_used_and_the_internal_name_still_comes_from_the_folder() {
    let temp = TempHome::new();
    let nook = NookDir::new(temp.nook_dir());
    let repo = temp.path().join("repo");
    init_repo(&repo);

    let project = added(&nook, &repo, Some("Shop API"));
    assert_name(&project.name, "repo");
    assert_eq!(project.display_name, display("Shop API"));
    assert_eq!(
        Registry::load(&nook)
            .unwrap()
            .find_by_name(&project.name)
            .unwrap(),
        project
    );
}

#[test]
fn a_linked_worktree_gives_the_folder_of_the_main_worktree() {
    let temp = TempHome::new();
    let nook = NookDir::new(temp.nook_dir());
    let repo = temp.path().join("shop");
    init_repo(&repo);
    let worktree = temp.path().join("wt");
    add_worktree(&repo, &worktree);

    let project = added(&nook, &worktree, None);
    assert_name(&project.name, "shop");
    assert_eq!(project.display_name, display("shop"));
    let registry = Registry::load(&nook).unwrap();
    assert_eq!(registry.resolve(&repo).unwrap(), project);
    assert_eq!(registry.resolve(&worktree).unwrap(), project);
}

#[test]
fn a_separate_git_dir_resolves_from_every_worktree_and_names_the_worktree_folder() {
    let temp = TempHome::new();
    let nook = NookDir::new(temp.nook_dir());
    let repo = temp.path().join("My Repo");
    let separate = temp.path().join("separate");
    std::fs::create_dir(&repo).unwrap();
    let separate_arg = format!("--separate-git-dir={}", separate.display());
    git(&repo, &["init", "-b", "main", &separate_arg]);
    git(&repo, &["commit", "--allow-empty", "-m", "init"]);
    let worktree = temp.path().join("wt");
    add_worktree(&repo, &worktree);

    let project = added(&nook, &repo, None);
    assert_eq!(project.git_dir, separate.canonicalize().unwrap());
    assert_name(&project.name, "my-repo");
    assert_eq!(project.display_name, display("My Repo"));
    let registry = Registry::load(&nook).unwrap();
    assert_eq!(registry.resolve(&worktree).unwrap(), project);
}

#[test]
fn a_submodule_is_named_after_its_own_folder() {
    let temp = TempHome::new();
    let nook = NookDir::new(temp.nook_dir());
    let library = temp.path().join("library");
    init_repo(&library);
    let outer = temp.path().join("outer");
    init_repo(&outer);
    git(
        &outer,
        &[
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "add",
            library.to_str().unwrap(),
            "deps/lib",
        ],
    );

    let project = added(&nook, &outer.join("deps/lib"), None);
    assert_name(&project.name, "lib");
    assert_eq!(project.display_name, display("lib"));
}

#[test]
fn two_repositories_with_the_same_folder_name_get_different_internal_names() {
    let temp = TempHome::new();
    let nook = NookDir::new(temp.nook_dir());
    let first = temp.path().join("one/api");
    let second = temp.path().join("two/api");
    init_repo(&first);
    init_repo(&second);

    let first = added(&nook, &first, None);
    let second = added(&nook, &second, None);
    assert_name(&first.name, "api");
    assert_name(&second.name, "api");
    assert_ne!(first.name, second.name);
    assert_eq!(first.display_name, second.display_name);
    assert_eq!(Registry::load(&nook).unwrap().projects().count(), 2);
}

#[test]
fn a_taken_internal_name_is_drawn_again_and_nothing_is_overwritten() {
    let temp = TempHome::new();
    let nook = NookDir::new(temp.nook_dir());
    let other = temp.path().join("other");
    init_repo(&other);
    temp.register_project("repo-aaaa", &other);
    // Data that an entry deleted by hand left behind.
    let leftover = nook.project_dir(&name("repo-bbbb")).join("logs");
    std::fs::create_dir_all(&leftover).unwrap();
    std::fs::write(leftover.join("note"), "keep").unwrap();
    let leftover_worktrees = nook.worktrees(&name("repo-cccc"));
    std::fs::create_dir_all(&leftover_worktrees).unwrap();
    let registry_before = std::fs::read_to_string(nook.projects_file()).unwrap();
    let repo = temp.path().join("repo");
    init_repo(&repo);

    let draws = RefCell::new(["aaaa", "bbbb", "cccc", "dddd", "eeee"].into_iter());
    let registration = register_with(&nook, &repo, None, || {
        draws.borrow_mut().next().unwrap().to_owned()
    })
    .unwrap();

    let Registration::Added(project) = registration else {
        panic!("{registration:?}");
    };
    assert_eq!(project.name, name("repo-dddd"));
    assert_eq!(draws.borrow_mut().next(), Some("eeee"));
    assert_eq!(
        std::fs::read_to_string(leftover.join("note")).unwrap(),
        "keep"
    );
    let text = std::fs::read_to_string(nook.projects_file()).unwrap();
    assert!(text.starts_with(&registry_before), "{text}");
    let registry = Registry::load(&nook).unwrap();
    let names: Vec<_> = registry.projects().map(|p| p.name.to_string()).collect();
    assert_eq!(names, ["repo-aaaa", "repo-dddd"]);
    assert_eq!(
        registry.find_by_name(&name("repo-aaaa")).unwrap().git_dir,
        other.join(".git")
    );
}

#[test]
fn registering_again_changes_nothing() {
    let temp = TempHome::new();
    let nook = NookDir::new(temp.nook_dir());
    let repo = temp.path().join("repo");
    init_repo(&repo);
    let project = added(&nook, &repo, Some("Shop"));
    let before = std::fs::read(nook.projects_file()).unwrap();

    for given in [None, Some(display("Shop")), Some(display("Other"))] {
        assert_eq!(
            register(&nook, &repo, given).unwrap(),
            Registration::AlreadyRegistered(project.clone())
        );
    }
    assert_eq!(
        register(&nook, &repo.join(".git"), None).unwrap(),
        Registration::AlreadyRegistered(project)
    );
    assert_eq!(std::fs::read(nook.projects_file()).unwrap(), before);
}

#[test]
fn unregistered_repository_is_rejected() {
    let temp = TempHome::new();
    let nook = NookDir::new(temp.nook_dir());
    let repo = temp.path().join("repo");
    init_repo(&repo);

    let error = Registry::load(&nook).unwrap().resolve(&repo).unwrap_err();
    assert!(
        matches!(error, Error::ProjectNotRegistered { .. }),
        "{error:?}"
    );
    let message = error.to_string();
    assert!(message.contains("run `nook init` in it"), "{message}");
    assert!(
        message.contains("`nook project relocate <project>`") && message.contains("was moved"),
        "{message}"
    );
}

#[test]
fn non_repository_suggests_git_init() {
    let temp = TempHome::new();
    let nook = NookDir::new(temp.nook_dir());
    let plain = temp.path().join("plain");
    std::fs::create_dir(&plain).unwrap();

    let error = register(&nook, &plain, None).unwrap_err();
    assert_eq!(
        error.to_string(),
        format!(
            "{} is not in a Git repository; nook needs Git, so run `git init` there first",
            plain.display()
        )
    );
    assert!(!nook.projects_file().exists());
}

#[test]
fn missing_directory_is_reported_as_such() {
    let temp = TempHome::new();
    let missing = temp.path().join("missing");
    assert_eq!(
        find_repository(&missing).unwrap_err().to_string(),
        format!("{} is not a directory", missing.display())
    );
}

#[test]
fn worktree_of_a_moved_repository_does_not_suggest_git_init() {
    let temp = TempHome::new();
    let repo = temp.path().join("repo");
    init_repo(&repo);
    let worktree = temp.path().join("wt");
    add_worktree(&repo, &worktree);
    std::fs::rename(&repo, temp.path().join("moved")).unwrap();

    // What Git says depends on its version.
    let message = find_repository(&worktree).unwrap_err().to_string();
    let failed = "git rev-parse --git-common-dir --is-bare-repository failed: fatal: ";
    assert!(message.starts_with(failed), "{message}");
    assert!(!message.contains("git init"), "{message}");
}

#[test]
fn bare_repository_is_rejected() {
    let temp = TempHome::new();
    let bare = temp.path().join("bare.git");
    std::fs::create_dir(&bare).unwrap();
    git(&bare, &["init", "--bare"]);
    assert_eq!(
        find_repository(&bare).unwrap_err().to_string(),
        format!(
            "{} is a bare repository; register a repository that has a worktree",
            bare.join(".").display()
        )
    );
}

#[test]
fn registry_file_is_private_and_keeps_unknown_keys() {
    let temp = TempHome::new();
    let nook = NookDir::new(temp.nook_dir());
    nook.create().unwrap();
    let old = "future = 1\n\n[projects.old]\ngit_dir = \"/src/old/.git\"\nfuture = true\n";
    std::fs::write(nook.projects_file(), old).unwrap();
    let repo = temp.path().join("repo");
    init_repo(&repo);

    added(&nook, &repo, None);
    let text = std::fs::read_to_string(nook.projects_file()).unwrap();
    let document: toml::Table = text.parse().unwrap();
    assert_eq!(document["future"].as_integer(), Some(1), "{text}");
    assert_eq!(
        document["projects"]["old"]["future"].as_bool(),
        Some(true),
        "{text}"
    );
    // The entry without a display name is not rewritten.
    assert!(
        !document["projects"]["old"]
            .as_table()
            .unwrap()
            .contains_key("name")
    );
    let names: Vec<String> = Registry::load(&nook)
        .unwrap()
        .projects()
        .map(|project| project.display_name.to_string())
        .collect();
    assert_eq!(names, ["old", "repo"]);
    let mode = std::fs::metadata(nook.projects_file())
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o600);
}

#[test]
fn an_entry_without_a_display_name_shows_its_key() {
    let temp = TempHome::new();
    let nook = NookDir::new(temp.nook_dir());
    let repo = temp.path().join("repo");
    init_repo(&repo);
    temp.register_project("my-app", &repo);

    let registry = Registry::load(&nook).unwrap();
    let project = registry.resolve(&repo).unwrap();
    assert_eq!(project.name, name("my-app"));
    assert_eq!(project.display_name, display("my-app"));
    assert_eq!(registry.label(&project), "my-app");
    assert_eq!(
        register(&nook, &repo, None).unwrap(),
        Registration::AlreadyRegistered(project)
    );
}

#[test]
fn rename_changes_only_the_name_of_the_entry() {
    let temp = TempHome::new();
    let nook = NookDir::new(temp.nook_dir());
    nook.create().unwrap();
    let repo = temp.path().join("repo");
    init_repo(&repo);
    let git_dir = repo.join(".git");
    std::fs::write(
        nook.projects_file(),
        format!(
            "future = 1\n\n[projects.app-k3x9]\nname = \"Old\"\nfuture = true\n\
             git_dir = {:?}\n\n[projects.legacy]\ngit_dir = \"/src/legacy/.git\"\n",
            git_dir.to_str().unwrap()
        ),
    )
    .unwrap();

    let project = rename(&nook, &name("app-k3x9"), display("Shop API")).unwrap();

    assert_eq!(project.name, name("app-k3x9"));
    assert_eq!(project.display_name, display("Shop API"));
    let text = std::fs::read_to_string(nook.projects_file()).unwrap();
    let document: toml::Table = text.parse().unwrap();
    assert_eq!(document["future"].as_integer(), Some(1), "{text}");
    let entry = document["projects"]["app-k3x9"].as_table().unwrap();
    assert_eq!(entry["name"].as_str(), Some("Shop API"));
    assert_eq!(entry["future"].as_bool(), Some(true));
    assert_eq!(entry["git_dir"].as_str(), git_dir.to_str());
    let legacy = document["projects"]["legacy"].as_table().unwrap();
    assert_eq!(legacy.len(), 1, "{text}");
    let registry = Registry::load(&nook).unwrap();
    assert_eq!(registry.resolve(&repo).unwrap(), project);
    // Nothing was moved or created for the project.
    assert!(!nook.project_dir(&project.name).exists());
    assert!(!nook.worktrees(&project.name).exists());
}

#[test]
fn rename_of_an_entry_without_a_display_name_adds_the_name() {
    let temp = TempHome::new();
    let nook = NookDir::new(temp.nook_dir());
    let repo = temp.path().join("repo");
    init_repo(&repo);
    temp.register_project("app", &repo);

    rename(&nook, &name("app"), display("Shop")).unwrap();

    let project = Registry::load(&nook).unwrap().resolve(&repo).unwrap();
    assert_eq!(project.name, name("app"));
    assert_eq!(project.display_name, display("Shop"));
}

#[test]
fn rename_of_an_unknown_project_is_rejected() {
    let temp = TempHome::new();
    let nook = NookDir::new(temp.nook_dir());
    let repo = temp.path().join("repo");
    init_repo(&repo);
    let other = added(&nook, &repo, None);
    let before = std::fs::read_to_string(nook.projects_file()).unwrap();

    let error = rename(&nook, &name("unknown"), display("Shop")).unwrap_err();

    assert!(matches!(error, Error::ProjectNotFound { .. }), "{error:?}");
    assert_eq!(
        std::fs::read_to_string(nook.projects_file()).unwrap(),
        before
    );
    assert_eq!(
        Registry::load(&nook)
            .unwrap()
            .find_by_name(&other.name)
            .unwrap(),
        other
    );
}

#[test]
fn a_project_whose_repository_is_gone_can_be_renamed() {
    let temp = TempHome::new();
    let nook = NookDir::new(temp.nook_dir());
    let repo = temp.path().join("repo");
    init_repo(&repo);
    let project = added(&nook, &repo, None);
    std::fs::remove_dir_all(&repo).unwrap();

    let renamed = rename(&nook, &project.name, display("Shop")).unwrap();

    assert_eq!(renamed.display_name, display("Shop"));
    assert_eq!(renamed.git_dir, project.git_dir);
    let registry = Registry::load(&nook).unwrap();
    assert_eq!(registry.find_by_name(&project.name).unwrap(), renamed);
}

#[test]
fn a_moved_repository_is_found_again_after_relocate_and_keeps_its_data() {
    let temp = TempHome::new();
    let nook = NookDir::new(temp.nook_dir());
    let repo = temp.path().join("repo");
    init_repo(&repo);
    let before = added(&nook, &repo, Some("Shop"));
    let data = nook.project_dir(&before.name).join("note");
    std::fs::create_dir_all(data.parent().unwrap()).unwrap();
    std::fs::write(&data, "keep").unwrap();
    let moved = temp.path().join("moved");
    std::fs::rename(&repo, &moved).unwrap();
    let in_subdirectory = moved.join("src");
    std::fs::create_dir(&in_subdirectory).unwrap();

    let relocation = relocate(&nook, &before.name, &in_subdirectory).unwrap();

    let project = Project {
        git_dir: moved.join(".git"),
        ..before
    };
    assert_eq!(relocation.project, project);
    assert_eq!(relocation.unrepaired, None);
    let resolved = Registry::load(&nook).unwrap().resolve(&moved).unwrap();
    assert_eq!(resolved, project);
    assert_eq!(std::fs::read_to_string(&data).unwrap(), "keep");

    let written = std::fs::read(nook.projects_file()).unwrap();
    let again = relocate(&nook, &project.name, &moved).unwrap();
    assert_eq!(again.project, project);
    assert_eq!(std::fs::read(nook.projects_file()).unwrap(), written);
}

#[test]
fn relocate_repairs_the_worktrees_of_a_moved_repository_and_reports_the_others() {
    let temp = TempHome::new();
    let nook = NookDir::new(temp.nook_dir());
    let repo = temp.path().join("repo");
    init_repo(&repo);
    let good = temp.path().join("good");
    add_worktree(&repo, &good);
    let broken = temp.path().join("broken");
    git(
        &repo,
        &["worktree", "add", "-b", "other", broken.to_str().unwrap()],
    );
    std::fs::remove_file(broken.join(".git")).unwrap();
    std::fs::create_dir(broken.join(".git")).unwrap();
    let project = added(&nook, &repo, None);
    let moved = temp.path().join("moved");
    std::fs::rename(&repo, &moved).unwrap();
    find_repository(&good).unwrap_err();

    let relocation = relocate(&nook, &project.name, &moved).unwrap();

    let unrepaired = relocation.unrepaired.unwrap();
    assert!(
        unrepaired.contains(broken.to_str().unwrap()),
        "{unrepaired}"
    );
    let registry = Registry::load(&nook).unwrap();
    assert_eq!(registry.resolve(&good).unwrap(), relocation.project);
}

/// Relocating is the way out for whoever has it somewhere else now.
#[test]
fn relocate_works_also_if_the_old_place_cannot_be_looked_up() {
    let temp = TempHome::new();
    let nook = NookDir::new(temp.nook_dir());
    let repo = temp.path().join("repo");
    init_repo(&repo);
    let worktree = temp.path().join("wt");
    add_worktree(&repo, &worktree);
    let project = added(&nook, &repo, None);
    let moved = temp.path().join("moved");
    std::fs::rename(&repo, &moved).unwrap();
    // Also root cannot follow a link to itself.
    symlink(&repo, &repo).unwrap();

    let relocation = relocate(&nook, &project.name, &moved).unwrap();

    assert_eq!(relocation.unrepaired, None);
    let registry = Registry::load(&nook).unwrap();
    assert_eq!(registry.resolve(&worktree).unwrap(), relocation.project);
}

#[test]
fn relocate_makes_nothing_where_the_disk_of_the_project_is_away() {
    let temp = TempHome::new();
    let nook = NookDir::new(temp.nook_dir());
    let repo = temp.path().join("repo");
    init_repo(&repo);
    let project = added(&nook, &repo, None);
    let moved = temp.path().join("moved");
    std::fs::rename(&repo, &moved).unwrap();
    let (place, link) = (temp.path().join("place"), nook.project_dir(&project.name));
    std::fs::create_dir(&place).unwrap();
    std::fs::create_dir_all(link.parent().unwrap()).unwrap();
    symlink(&place, &link).unwrap();
    let before = std::fs::read(nook.projects_file()).unwrap();

    let error = describe(&relocate(&nook, &project.name, &moved).unwrap_err());

    assert!(error.contains("or delete the link"), "{error}");
    assert_eq!(std::fs::read_dir(&place).unwrap().count(), 0);
    assert_eq!(std::fs::read(nook.projects_file()).unwrap(), before);
    std::fs::remove_file(&link).unwrap();
    relocate(&nook, &project.name, &moved).unwrap();
}

#[test]
fn relocate_to_a_copy_leaves_the_worktrees_with_the_original() {
    let temp = TempHome::new();
    let nook = NookDir::new(temp.nook_dir());
    let repo = temp.path().join("repo");
    init_repo(&repo);
    let worktree = temp.path().join("wt");
    add_worktree(&repo, &worktree);
    let project = added(&nook, &repo, None);
    let copy = temp.path().join("copy");
    let mut cp = std::process::Command::new("cp");
    let copied = crate::spawn::output(cp.arg("-R").args([&repo, &copy])).unwrap();
    assert!(copied.status.success());

    relocate(&nook, &project.name, &copy).unwrap();

    let registry = Registry::load(&nook).unwrap();
    assert_eq!(registry.resolve(&copy).unwrap().name, project.name);
    assert_eq!(find_repository(&worktree).unwrap(), repo.join(".git"));
}

#[test]
fn relocate_to_the_repository_of_another_project_changes_nothing() {
    let temp = TempHome::new();
    let nook = NookDir::new(temp.nook_dir());
    let first = temp.path().join("first");
    let second = temp.path().join("second");
    init_repo(&first);
    init_repo(&second);
    let first = added(&nook, &first, None);
    let other = added(&nook, &second, None);
    let before = std::fs::read(nook.projects_file()).unwrap();

    let error = relocate(&nook, &first.name, &second).unwrap_err();

    assert_eq!(
        error.to_string(),
        format!(
            "the repository {} is already registered as the project \"second\"; to use it for \
             this project, first run `nook project remove {}`",
            other.git_dir.display(),
            other.name
        )
    );
    let error = relocate(&nook, &name("nope"), &second).unwrap_err();
    assert!(matches!(error, Error::ProjectNotFound { .. }), "{error:?}");
    assert_eq!(std::fs::read(nook.projects_file()).unwrap(), before);
}

#[test]
fn an_unregistered_project_is_gone_until_its_repository_is_registered_again() {
    let temp = TempHome::new();
    let nook = NookDir::new(temp.nook_dir());
    let repo = temp.path().join("repo");
    let other = temp.path().join("other");
    init_repo(&repo);
    init_repo(&other);
    let project = added(&nook, &repo, Some("Shop"));
    let other = added(&nook, &other, None);

    let (removed, _) = unregister(&nook, &project.name).unwrap();
    assert_eq!(removed, project);

    let registry = Registry::load(&nook).unwrap();
    for result in [
        registry.find_by_name(&project.name),
        registry.find("Shop"),
        unregister(&nook, &project.name).map(|(project, _)| project),
    ] {
        assert!(
            matches!(result, Err(Error::ProjectNotFound { .. })),
            "{result:?}"
        );
    }
    assert!(matches!(
        registry.resolve(&repo),
        Err(Error::ProjectNotRegistered { .. })
    ));
    assert_eq!(registry.projects().collect::<Vec<_>>(), [other]);

    assert_eq!(
        register(&nook, &repo, None).unwrap(),
        Registration::Restored(project.clone())
    );
    assert_eq!(
        register(&nook, &repo, None).unwrap(),
        Registration::AlreadyRegistered(project.clone())
    );

    unregister(&nook, &project.name).unwrap();
    let renamed = Project {
        display_name: display("New"),
        ..project
    };
    assert_eq!(
        register(&nook, &repo, Some(display("New"))).unwrap(),
        Registration::Restored(renamed.clone())
    );
    let registry = Registry::load(&nook).unwrap();
    assert_eq!(registry.resolve(&repo).unwrap(), renamed);
}

#[test]
fn a_new_project_is_written_with_the_time_it_was_added_at() {
    let temp = TempHome::new();
    let nook = NookDir::new(temp.nook_dir());
    let repo = temp.path().join("repo");
    init_repo(&repo);
    let before = super::now_ms();

    let project = added(&nook, &repo, None);

    let after = super::now_ms();
    let text = std::fs::read_to_string(nook.projects_file()).unwrap();
    let document: toml::Table = text.parse().unwrap();
    let entry = document["projects"][project.name.as_str()]
        .as_table()
        .unwrap();
    let at_ms = entry["added_at_ms"].as_integer().expect(&text);
    assert!((before..=after).contains(&at_ms), "{at_ms} in {text}");
}

#[test]
fn projects_are_ordered_by_the_time_they_were_added_at() {
    let registry = Registry::parse(
        "[projects.c-3333]\ngit_dir = \"/src/c/.git\"\nadded_at_ms = 10\n\
         [projects.b-2222]\ngit_dir = \"/src/b/.git\"\nadded_at_ms = 30\n\
         [projects.a-1111]\ngit_dir = \"/src/a/.git\"\nadded_at_ms = 20\n\
         [projects.e-5555]\ngit_dir = \"/src/e/.git\"\nadded_at_ms = 20\n\
         [projects.z-9999]\ngit_dir = \"/src/z/.git\"\n\
         [projects.d-4444]\ngit_dir = \"/src/d/.git\"\n\
         [projects.f-6666]\ngit_dir = \"/src/f/.git\"\nadded_at_ms = 5\nremoved_at_ms = 1\n",
    )
    .unwrap();

    let order: Vec<_> = registry
        .in_order_added()
        .into_iter()
        .map(|project| project.name.to_string())
        .collect();

    assert_eq!(
        order,
        ["d-4444", "z-9999", "c-3333", "a-1111", "e-5555", "b-2222"]
    );
    // The other order stays as it was.
    let by_name: Vec<_> = registry.projects().map(|project| project.name).collect();
    assert_eq!(by_name.first(), Some(&name("a-1111")));
}

#[test]
fn projects_are_registered_in_the_order_they_are_listed() {
    let temp = TempHome::new();
    let nook = NookDir::new(temp.nook_dir());
    let mut expected = Vec::new();
    for folder in ["m", "b", "x"] {
        let repo = temp.path().join(folder);
        init_repo(&repo);
        expected.push(added(&nook, &repo, None));
        // The time has a resolution of a millisecond.
        std::thread::sleep(std::time::Duration::from_millis(2));
    }

    let registry = Registry::load(&nook).unwrap();

    assert_eq!(registry.in_order_added(), expected);
}

#[test]
fn a_restored_project_returns_to_its_place() {
    let temp = TempHome::new();
    let nook = NookDir::new(temp.nook_dir());
    let mut projects = Vec::new();
    for folder in ["x", "a", "m"] {
        let repo = temp.path().join(folder);
        init_repo(&repo);
        projects.push(added(&nook, &repo, None));
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    unregister(&nook, &projects[0].name).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(2));

    let registry = Registry::load(&nook).unwrap();
    assert_eq!(registry.in_order_added(), projects[1..]);
    register(&nook, &temp.path().join("x"), None).unwrap();

    let registry = Registry::load(&nook).unwrap();
    assert_eq!(registry.in_order_added(), projects);
}

#[test]
fn the_internal_name_of_a_removed_project_is_not_given_to_another_one() {
    let temp = TempHome::new();
    let nook = NookDir::new(temp.nook_dir());
    let removed = temp.path().join("one/repo");
    let repo = temp.path().join("two/repo");
    init_repo(&removed);
    init_repo(&repo);
    temp.register_project("repo-aaaa", &removed);
    unregister(&nook, &name("repo-aaaa")).unwrap();

    let mut draws = ["aaaa", "bbbb"].into_iter();
    let registration =
        register_with(&nook, &repo, None, || draws.next().unwrap().to_owned()).unwrap();

    let Registration::Added(project) = registration else {
        panic!("{registration:?}");
    };
    assert_eq!(project.name, name("repo-bbbb"));
}

/// A moved repository that was registered as a new project by mistake.
#[test]
fn of_two_removed_projects_with_one_repository_the_last_one_is_restored() {
    let temp = TempHome::new();
    let nook = NookDir::new(temp.nook_dir());
    let repo = temp.path().join("repo");
    init_repo(&repo);
    let moved = temp.path().join("moved");
    // Both orders, so that neither the first nor the last name always wins.
    for (old, new) in [("a", "b"), ("d", "c")] {
        temp.register_project(old, &repo);
        std::fs::rename(&repo, &moved).unwrap();
        temp.register_project(new, &moved);
        unregister(&nook, &name(new)).unwrap();
        relocate(&nook, &name(old), &moved).unwrap();
        // The time is in milliseconds, and two removals must differ.
        std::thread::sleep(std::time::Duration::from_millis(5));
        unregister(&nook, &name(old)).unwrap();

        let registration = register(&nook, &moved, None).unwrap();

        assert!(
            matches!(&registration, Registration::Restored(project) if project.name == name(old)),
            "{registration:?}"
        );
        unregister(&nook, &name(old)).unwrap();
        std::fs::rename(&moved, &repo).unwrap();
    }
}

#[test]
fn unknown_keys_survive_unregister_register_and_relocate() {
    let temp = TempHome::new();
    let nook = NookDir::new(temp.nook_dir());
    let repo = temp.path().join("repo");
    init_repo(&repo);
    temp.register_project("app", &repo);
    let registry = std::fs::read_to_string(nook.projects_file()).unwrap();
    let registry = format!("future = 1\n\n{}\nfuture = true\n", registry.trim_end());
    std::fs::write(nook.projects_file(), registry).unwrap();
    let entry = || {
        let text = std::fs::read_to_string(nook.projects_file()).unwrap();
        let document: toml::Table = text.parse().unwrap();
        assert_eq!(document["future"].as_integer(), Some(1), "{text}");
        let entry = document["projects"]["app"].as_table().unwrap().clone();
        assert_eq!(entry["future"].as_bool(), Some(true), "{text}");
        entry
    };
    let before = entry();

    unregister(&nook, &name("app")).unwrap();
    assert_eq!(entry().len(), before.len() + 1);
    register(&nook, &repo, None).unwrap();
    assert_eq!(entry(), before);

    let moved = temp.path().join("moved");
    std::fs::rename(&repo, &moved).unwrap();
    relocate(&nook, &name("app"), &moved).unwrap();
    assert_eq!(entry()["git_dir"].as_str(), moved.join(".git").to_str());
}

#[test]
fn a_date_that_is_an_unknown_key_survives_a_rename() {
    let temp = TempHome::new();
    let nook = NookDir::new(temp.nook_dir());
    let repo = temp.path().join("repo");
    init_repo(&repo);
    temp.register_project("app", &repo);
    let text = std::fs::read_to_string(nook.projects_file()).unwrap();
    std::fs::write(
        nook.projects_file(),
        format!("{}\nseen = 1979-05-27T07:32:00Z\n", text.trim_end()),
    )
    .unwrap();

    rename(&nook, &name("app"), display("Shop")).unwrap();

    let text = std::fs::read_to_string(nook.projects_file()).unwrap();
    assert!(text.contains("seen = 1979-05-27T07:32:00Z"), "{text}");
}

#[test]
fn a_path_written_by_hand_matches_through_a_symbolic_link() {
    let temp = TempHome::new();
    let nook = NookDir::new(temp.nook_dir());
    let repo = temp.path().join("repo");
    init_repo(&repo);
    let link = temp.path().join("link");
    std::os::unix::fs::symlink(&repo, &link).unwrap();
    nook.create().unwrap();
    std::fs::write(
        nook.projects_file(),
        format!(
            "[projects.gone]\ngit_dir = \"/nonexistent/.git\"\n\
             [projects.app]\ngit_dir = {:?}\n",
            link.join(".git").to_str().unwrap()
        ),
    )
    .unwrap();

    let registry = Registry::load(&nook).unwrap();
    assert_eq!(registry.resolve(&repo).unwrap().name, name("app"));
    assert!(matches!(
        register(&nook, &repo, None).unwrap(),
        Registration::AlreadyRegistered(_)
    ));
    unregister(&nook, &name("app")).unwrap();
    assert!(matches!(
        register(&nook, &repo, None).unwrap(),
        Registration::Restored(project) if project.name == name("app")
    ));
}

#[test]
fn a_project_is_found_by_its_internal_name_or_by_a_display_name_of_its_own() {
    let registry = Registry::parse(
        "[projects.a-1111]\nname = \"Shop\"\ngit_dir = \"/src/a/.git\"\n\
         [projects.b-2222]\nname = \"Shop\"\ngit_dir = \"/src/b/.git\"\n\
         [projects.c-3333]\nname = \"a-1111\"\ngit_dir = \"/src/c/.git\"\n\
         [projects.d-4444]\nname = \"My App\"\ngit_dir = \"/src/d/.git\"\n\
         [projects.e-5555]\nname = \"My App\"\ngit_dir = \"/src/e/.git\"\n\
         removed_at_ms = 1\n",
    )
    .unwrap();
    for (text, expected) in [
        ("b-2222", "b-2222"),
        ("a-1111", "a-1111"),
        ("My App", "d-4444"),
    ] {
        assert_eq!(registry.find(text).unwrap().name, name(expected));
    }
    let message = registry.find("Shop").unwrap_err().to_string();
    assert!(
        message.contains("a-1111 (/src/a/.git), b-2222 (/src/b/.git)"),
        "{message}"
    );
    let message = registry.find("No Such").unwrap_err().to_string();
    assert!(message.contains("\"No Such\""), "{message}");
}

#[test]
fn projects_with_the_same_display_name_are_told_apart_by_their_folder() {
    let registry = Registry::parse(
        "[projects.a-1111]\nname = \"Shop\"\ngit_dir = \"/src/a/.git\"\n\
         [projects.b-2222]\nname = \"Shop\"\ngit_dir = \"/src/modules/b\"\n\
         [projects.c-3333]\nname = \"Other\"\ngit_dir = \"/src/c/.git\"\n\
         [projects.legacy]\ngit_dir = \"/src/legacy/.git\"\n",
    )
    .unwrap();
    let labels: Vec<String> = registry
        .projects()
        .map(|project| registry.label(&project))
        .collect();
    assert_eq!(
        labels,
        ["Shop (/src/a)", "Shop (/src/modules/b)", "Other", "legacy"]
    );
}

#[test]
fn a_key_that_is_the_display_name_can_equal_another_one() {
    let registry = Registry::parse(
        "[projects.api]\ngit_dir = \"/src/x/.git\"\n\
         [projects.api-1111]\nname = \"api\"\ngit_dir = \"/src/api/.git\"\n",
    )
    .unwrap();
    let labels: Vec<String> = registry
        .projects()
        .map(|project| registry.label(&project))
        .collect();
    assert_eq!(labels, ["api (/src/x)", "api (/src/api)"]);
}

#[test]
fn a_change_of_the_registry_waits_for_the_lock() {
    let temp = TempHome::new();
    let nook = NookDir::new(temp.nook_dir());
    let repo = temp.path().join("repo");
    init_repo(&repo);
    let project = added(&nook, &repo, None);
    let lock = ProjectLock::acquire(&nook.projects_lock()).unwrap();
    let (done, finished) = std::sync::mpsc::channel();

    std::thread::scope(|scope| {
        scope.spawn(|| {
            rename(&nook, &project.name, display("Shop")).unwrap();
            done.send(()).unwrap();
        });
        let waited = finished.recv_timeout(std::time::Duration::from_millis(300));
        assert!(waited.is_err(), "the change did not wait for the lock");
        drop(lock);
        finished
            .recv_timeout(std::time::Duration::from_secs(30))
            .expect("the change went on when the lock was released");
    });

    let registry = Registry::load(&nook).unwrap();
    assert_eq!(
        registry.find_by_name(&project.name).unwrap().display_name,
        display("Shop")
    );
}

#[test]
fn the_registry_is_replaced_in_one_rename() {
    use std::io::Read;

    let temp = TempHome::new();
    let nook = NookDir::new(temp.nook_dir());
    let repo = temp.path().join("repo");
    init_repo(&repo);
    let project = added(&nook, &repo, None);
    let before = std::fs::read_to_string(nook.projects_file()).unwrap();
    let mut reader = std::fs::File::open(nook.projects_file()).unwrap();

    rename(&nook, &project.name, display("Shop")).unwrap();

    // A reader that opened the file earlier sees all of the old one, and no
    // file is left beside the new one.
    let mut seen = String::new();
    reader.read_to_string(&mut seen).unwrap();
    assert_eq!(seen, before);
    let after = std::fs::read_to_string(nook.projects_file()).unwrap();
    assert!(after.contains("Shop"), "{after}");
    let left = std::fs::read_dir(nook.root()).unwrap();
    let mut left: Vec<_> = left.map(|entry| entry.unwrap().file_name()).collect();
    left.sort();
    assert_eq!(left, ["projects.toml", "projects.toml.lock"]);
}

#[test]
fn missing_registry_is_empty() {
    let temp = TempHome::new();
    let nook = NookDir::new(temp.nook_dir());
    assert_eq!(Registry::load(&nook).unwrap().projects().count(), 0);
}

#[test]
fn invalid_registry_is_rejected() {
    // Each message shows the line, marks the value in it, and says what is wrong.
    for (text, marked, expected) in [
        ("projects = 1", "1", "invalid type: integer `1`"),
        (
            "[projects.App]\ngit_dir = \"/a\"",
            "App",
            "invalid project name \"App\"",
        ),
        (
            "[projects.app]",
            "[projects.app]",
            "missing field `git_dir`",
        ),
        ("[projects]\napp = 1", "1", "invalid type: integer `1`"),
        (
            "[projects.app]\ngit_dir = \"rel\"",
            "\"rel\"",
            "must be an absolute path",
        ),
        (
            "[projects.app]\ngit_dir = \"/a\"\nremoved_at_ms = true",
            "true",
            "invalid type: boolean `true`",
        ),
        (
            "[projects.app]\ngit_dir = \"/a\"\nadded_at_ms = \"now\"",
            "\"now\"",
            "invalid type: string \"now\"",
        ),
        (
            "[projects.app]\ngit_dir = \"/a\"\nname = 1",
            "1",
            "invalid type: integer `1`",
        ),
        (
            "[projects.app]\ngit_dir = \"/a\"\nname = 1979-05-27",
            "1979-05-27",
            "invalid type: ",
        ),
        (
            "[projects.app]\ngit_dir = \"/a\"\nname = \" \"",
            "\" \"",
            "invalid project name \" \": it is blank",
        ),
        (
            "[projects.app]\ngit_dir = \"/a\"\nname = \"a\\nb\"",
            "\"a\\nb\"",
            "it contains a control character",
        ),
    ] {
        let reason = Registry::parse(text).unwrap_err();
        let mark = format!(" {}\n", "^".repeat(marked.len()));
        assert!(reason.contains(&mark), "{text:?}: {reason}");
        assert!(reason.contains(expected), "{text:?}: {reason}");
    }
}
