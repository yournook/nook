//! Creating the branch and worktree of a task, against real repositories.

use std::collections::BTreeSet;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;

use nook_core::Error;
use nook_core::records::config::{self};
use nook_core::records::store::EventStore;
use nook_core::records::task::{Task, TaskId, TaskState};
use nook_core::records::transition::Trigger;
use nook_core::repository::branch::{self, BranchName, default_branch};
use nook_core::repository::project::ProjectName;
use nook_core::run::worktree;
use nook_core::system::paths::NookDir;
use nook_protocol::event::{StateChanged, TaskCreated};
use nook_test_support::{TempHome, TestRepo, git, worktree_paths};

const MINIMAL: &str = r#"
[[agent]]
name = "fake"
command = "claude"

[[gate]]
name = "test"
command = "cargo test"
"#;

struct Fixture {
    home: TempHome,
    repo: TestRepo,
    nook: NookDir,
    project: ProjectName,
    store: EventStore,
}

impl Fixture {
    /// A repository whose `main` has a valid `nook.toml` plus `extra_config`.
    fn new(extra_config: &str) -> Self {
        let home = TempHome::new();
        let repo = TestRepo::init(home.path().join("work/repo"));
        repo.write_nook_toml(&format!("{MINIMAL}{extra_config}"));
        repo.commit("add nook.toml");
        let nook = NookDir::new(home.nook_dir());
        let project: ProjectName = "app".parse().unwrap();
        let store = EventStore::create(&nook, &project).unwrap();
        Self {
            home,
            repo,
            nook,
            project,
            store,
        }
    }

    fn lock(&self) -> PathBuf {
        self.nook.project_lock(&self.project)
    }

    fn base(&self) -> String {
        let branch = default_branch(self.repo.path()).unwrap();
        let loaded = config::load(&self.nook, self.repo.path(), &branch).unwrap();
        loaded.base_branch().to_owned()
    }

    fn task(&mut self, branch: &BranchName) -> Result<Task, Error> {
        let worktree = self.nook.task_worktree(&self.project, branch);
        self.store.create_task(|_| {
            TaskCreated::new(
                Trigger::Run,
                branch.as_str().to_owned(),
                worktree,
                "run".to_owned(),
            )
            .unwrap()
        })
    }

    fn branch(&self, name: &str) -> BranchName {
        branch::parse(self.repo.path(), name).unwrap()
    }

    fn worktree_dir(&self, dir_name: &str) -> PathBuf {
        self.nook.worktrees(&self.project).join(dir_name)
    }

    /// The branches and the worktrees, as git lists them.
    fn refs_and_worktrees(&self) -> (String, String) {
        (
            self.repo.git(&["for-each-ref", "refs/heads"]),
            self.repo.git(&["worktree", "list", "--porcelain"]),
        )
    }
}

/// Set in the environment of the child of the test below.
const CHILD: &str = "NOOK_USER_OPTIONS_CHILD";

/// Only the unit tests of `nook-core` leave these options out.
#[test]
fn options_that_the_user_gives_to_git_in_variables_count() {
    if std::env::var_os(CHILD).is_some() {
        let fixture = Fixture::new("");
        fixture.repo.git(&["branch", "develop"]);
        assert_eq!(default_branch(fixture.repo.path()).unwrap(), "develop");
        return;
    }
    let name = "worktree::options_that_the_user_gives_to_git_in_variables_count";
    let output = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", name, "--nocapture"])
        .env(CHILD, "1")
        .env("GIT_CONFIG_COUNT", "1")
        .env("GIT_CONFIG_KEY_0", "init.defaultBranch")
        .env("GIT_CONFIG_VALUE_0", "develop")
        .output()
        .unwrap();

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{stdout}\n{stderr}");
    assert!(stdout.contains("1 passed"), "{stdout}\n{stderr}");
}

#[test]
fn the_default_branch_name_gives_nook_1() {
    let mut fixture = Fixture::new("");
    let branch = BranchName::for_task(TaskId::new(1).unwrap());
    let task = fixture.task(&branch).unwrap();
    let base = fixture.base();

    let commit = worktree::create(&fixture.lock(), fixture.repo.path(), &task, &base).unwrap();

    assert_eq!(task.branch, "nook/1");
    assert_eq!(commit, fixture.repo.git(&["rev-parse", "main"]));
    assert_eq!(
        fixture.repo.git(&["rev-parse", "refs/heads/nook/1"]),
        commit
    );
    let expected = fixture.home.nook_dir().join("worktrees/app/nook-1");
    assert_eq!(task.worktree, expected);
    assert!(
        worktree_paths(fixture.repo.path()).contains(&expected.canonicalize().unwrap()),
        "{expected:?} is not in the worktree list"
    );
}

/// Protects `docs/security-model.md#what-nook-protects`,
/// "Other users cannot reach the daemon or its data."
#[test]
fn only_the_user_can_open_the_directories_of_the_worktrees() {
    use std::os::unix::fs::PermissionsExt as _;
    let mut fixture = Fixture::new("");
    let task = fixture.task(&fixture.branch("feature/login")).unwrap();
    let base = fixture.base();

    worktree::create(&fixture.lock(), fixture.repo.path(), &task, &base).unwrap();

    let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
    let directories = task.worktree.parent().unwrap();
    assert_eq!(mode(directories), 0o700);
    assert_eq!(mode(directories.parent().unwrap()), 0o700);
}

#[test]
fn a_slashed_branch_gets_a_dashed_directory() {
    let mut fixture = Fixture::new("");
    let task = fixture.task(&fixture.branch("feature/login")).unwrap();
    let base = fixture.base();

    worktree::create(&fixture.lock(), fixture.repo.path(), &task, &base).unwrap();

    let expected = fixture.worktree_dir("feature-login");
    assert_eq!(task.worktree, expected);
    assert_eq!(
        git(&expected, &["rev-parse", "--abbrev-ref", "HEAD"]),
        "feature/login"
    );
}

#[test]
fn a_directory_shared_by_two_branches_fails_in_the_store_and_leaves_git_alone() {
    let mut fixture = Fixture::new("");
    let base = fixture.base();
    let first = fixture.task(&fixture.branch("feature-login")).unwrap();
    worktree::create(&fixture.lock(), fixture.repo.path(), &first, &base).unwrap();
    let before = fixture.refs_and_worktrees();

    let error = fixture.task(&fixture.branch("feature/login")).unwrap_err();

    assert_eq!(
        error.to_string(),
        format!(
            "the worktree {} is already used by task 1",
            first.worktree.display()
        )
    );
    assert_eq!(fixture.refs_and_worktrees(), before);
}

#[test]
fn a_directory_shared_by_two_branches_fails_in_create_and_leaves_git_alone() {
    let mut fixture = Fixture::new("");
    let base = fixture.base();
    let first = fixture.task(&fixture.branch("feature-login")).unwrap();
    worktree::create(&fixture.lock(), fixture.repo.path(), &first, &base).unwrap();
    // A cleaned task frees its name in the store while its directory may remain.
    for (from, trigger) in [
        (TaskState::Preparing, Trigger::PreparationFailed),
        (TaskState::Error, Trigger::Clean),
    ] {
        let change = StateChanged::new(from, trigger, "test".to_owned()).unwrap();
        fixture.store.change_state(first.id, change).unwrap();
    }
    let second = fixture.task(&fixture.branch("feature/login")).unwrap();
    let before = fixture.refs_and_worktrees();

    let error = worktree::create(&fixture.lock(), fixture.repo.path(), &second, &base).unwrap_err();

    assert_eq!(
        error.to_string(),
        format!(
            "{} already exists, so the task was not started",
            second.worktree.display()
        )
    );
    assert_eq!(fixture.refs_and_worktrees(), before);
    assert_eq!(
        fixture
            .repo
            .git(&["for-each-ref", "refs/heads/feature/login"]),
        ""
    );
}

#[test]
fn an_existing_branch_is_refused_and_left_alone() {
    let mut fixture = Fixture::new("");
    fixture.repo.branch("feature/x");
    let pinned = fixture.repo.git(&["rev-parse", "feature/x"]);
    fixture.repo.write("later.txt", "later");
    fixture.repo.commit("move main on");
    let task = fixture.task(&fixture.branch("feature/x")).unwrap();
    let base = fixture.base();

    let error = worktree::create(&fixture.lock(), fixture.repo.path(), &task, &base).unwrap_err();

    assert_eq!(
        error.to_string(),
        "the branch \"feature/x\" already exists, so the task was not started"
    );
    assert_eq!(fixture.repo.git(&["rev-parse", "feature/x"]), pinned);
    assert!(!task.worktree.exists());
}

#[test]
fn the_configured_base_branch_is_where_the_new_branch_starts() {
    let mut fixture = Fixture::new("\n[worktree]\nbase = \"develop\"\n");
    fixture.repo.branch("develop");
    fixture.repo.git(&["switch", "-q", "develop"]);
    fixture.repo.write("dev.txt", "dev");
    let develop = fixture.repo.commit("work on develop");
    fixture.repo.git(&["switch", "-q", "main"]);
    let task = fixture.task(&fixture.branch("feature/x")).unwrap();
    let base = fixture.base();
    assert_eq!(base, "develop");

    let commit = worktree::create(&fixture.lock(), fixture.repo.path(), &task, &base).unwrap();

    assert_eq!(commit, develop);
    assert_eq!(fixture.repo.git(&["rev-parse", "feature/x"]), develop);
    assert_ne!(develop, fixture.repo.git(&["rev-parse", "main"]));
}

#[test]
fn without_a_configured_base_the_new_branch_starts_at_the_default_branch() {
    let mut fixture = Fixture::new("");
    fixture.repo.branch("develop");
    fixture.repo.git(&["switch", "-q", "develop"]);
    fixture.repo.write("dev.txt", "dev");
    fixture.repo.commit("work on develop");
    fixture.repo.git(&["switch", "-q", "main"]);
    let task = fixture.task(&fixture.branch("feature/x")).unwrap();
    let base = fixture.base();
    assert_eq!(base, "main");

    let commit = worktree::create(&fixture.lock(), fixture.repo.path(), &task, &base).unwrap();

    assert_eq!(commit, fixture.repo.git(&["rev-parse", "main"]));
    assert_eq!(fixture.repo.git(&["rev-parse", "feature/x"]), commit);
}

#[test]
fn an_unreachable_remote_does_not_matter_because_nothing_is_fetched() {
    let mut fixture = Fixture::new("");
    fixture
        .repo
        .git(&["remote", "add", "origin", "/nonexistent/path.git"]);
    let task = fixture.task(&fixture.branch("feature/x")).unwrap();
    let base = fixture.base();

    let commit = worktree::create(&fixture.lock(), fixture.repo.path(), &task, &base).unwrap();

    assert_eq!(fixture.repo.git(&["rev-parse", "feature/x"]), commit);
    assert!(task.worktree.is_dir());
}

#[test]
fn nothing_is_created_inside_or_next_to_the_repository() {
    let mut fixture = Fixture::new("");
    let task = fixture.task(&fixture.branch("feature/x")).unwrap();
    let base = fixture.base();
    let work = fixture.repo.path().parent().unwrap().to_owned();
    let listing = |dir: &Path| {
        let mut names: Vec<_> = std::fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        names.sort();
        names
    };
    let status = || fixture.repo.git(&["status", "--porcelain", "--ignored"]);
    let (status_before, listing_before) = (status(), listing(&work));

    worktree::create(&fixture.lock(), fixture.repo.path(), &task, &base).unwrap();

    assert_eq!(status(), status_before);
    assert_eq!(listing(&work), listing_before);
    assert_eq!(listing(&work).len(), 1);
}

#[test]
fn a_missing_base_branch_creates_nothing() {
    let mut fixture = Fixture::new("");
    let task = fixture.task(&fixture.branch("feature/x")).unwrap();

    let error = worktree::create(&fixture.lock(), fixture.repo.path(), &task, "nope").unwrap_err();

    assert!(
        matches!(error, Error::BranchNotFound { .. }),
        "got {error:?}"
    );
    assert!(!task.worktree.exists());
}

/// The lock of the project is nook's own file, so it is not kept there.
#[test]
fn nook_adds_no_file_of_its_own_to_the_git_directory() {
    let mut fixture = Fixture::new("");
    let git_dir = fixture.repo.path().join(".git");
    let entries = || -> BTreeSet<OsString> {
        let entries = std::fs::read_dir(&git_dir).unwrap();
        entries.map(|entry| entry.unwrap().file_name()).collect()
    };
    let before = entries();
    let branch = fixture.branch("nook/1");
    let task = fixture.task(&branch).unwrap();

    worktree::create(&fixture.lock(), fixture.repo.path(), &task, &fixture.base()).unwrap();

    let added: Vec<OsString> = entries().difference(&before).cloned().collect();
    assert_eq!(added, ["worktrees"]);
    assert!(fixture.lock().exists());
}

/// Nook lets Git do in several steps what it does in one by hand.
#[test]
fn a_hook_is_told_the_same_as_by_a_worktree_that_a_person_makes() {
    let mut fixture = Fixture::new("");
    let told = fixture.home.path().join("told");
    let hooks = fixture.home.path().join("hooks");
    std::fs::create_dir(&hooks).unwrap();
    let script = format!("#!/bin/sh\necho \"$(ls) $*\" >> {told:?}\n");
    nook_test_support::write_executable(&hooks.join("post-checkout"), &script);
    let hooks = ["config", "core.hooksPath", hooks.to_str().unwrap()];
    fixture.repo.git(&hooks);
    let task = fixture.task(&fixture.branch("nook/1")).unwrap();
    let by_hand = fixture.home.path().join("by-hand");
    let add = ["worktree", "add", "-q", "-b", "mine"];
    fixture
        .repo
        .git(&[&add[..], &[by_hand.to_str().unwrap()]].concat());

    worktree::create(&fixture.lock(), fixture.repo.path(), &task, "main").unwrap();

    let told = std::fs::read_to_string(told).unwrap();
    let (by_hand, by_nook) = told.trim_end().split_once('\n').unwrap();
    assert_eq!(by_nook, by_hand);
}
