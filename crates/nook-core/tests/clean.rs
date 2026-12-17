//! Cleaning tasks: removing their worktrees and branches, and cancelling
//! queued tasks, against real repositories.

use std::path::{Path, PathBuf};

use nook_core::Error;
use nook_core::config::default_branch;
use nook_core::event::{StateChanged, TaskCreated};
use nook_core::paths::NookDir;
use nook_core::project::ProjectName;
use nook_core::store::EventStore;
use nook_core::task::{Task, TaskId, TaskState};
use nook_core::transition::Trigger;
use nook_core::worktree::{self, BranchName, KeptBecause, Outcome};
use nook_test_support::{TempHome, TestRepo, git};

const MINIMAL: &str = r#"
[agent]
command = "claude"

[[gate.check]]
name = "test"
command = "cargo test"
"#;

/// The triggers that take a Preparing task to each finished state.
const TO_PASSED: [Trigger; 3] = [
    Trigger::PreparationSucceeded,
    Trigger::AgentSucceeded,
    Trigger::ChecksPassed,
];
const TO_FAILED: [Trigger; 3] = [
    Trigger::PreparationSucceeded,
    Trigger::AgentSucceeded,
    Trigger::CheckFailed,
];
const TO_ERROR: [Trigger; 1] = [Trigger::PreparationFailed];

struct Fixture {
    repo: TestRepo,
    nook: NookDir,
    project: ProjectName,
    store: EventStore,
    _home: TempHome,
}

impl Fixture {
    fn new() -> Self {
        let home = TempHome::new();
        let repo = TestRepo::init(home.path().join("work/repo"));
        repo.write_nook_toml(MINIMAL);
        repo.commit("add nook.toml");
        let nook = NookDir::new(home.nook_dir());
        let project: ProjectName = "app".parse().unwrap();
        let store = EventStore::open(&nook, &project).unwrap();
        Self {
            repo,
            nook,
            project,
            store,
            _home: home,
        }
    }

    fn base(&self) -> String {
        default_branch(self.repo.path()).unwrap()
    }

    /// A Preparing task on `branch`, with no branch or worktree in git.
    fn task(&mut self, branch: &str) -> Task {
        let branch = BranchName::parse(self.repo.path(), branch).unwrap();
        let worktree = self.nook.task_worktree(&self.project, &branch);
        self.store
            .create_task(|_| {
                TaskCreated::new(
                    Trigger::Run,
                    branch.as_str().to_owned(),
                    worktree,
                    "run".to_owned(),
                )
                .unwrap()
            })
            .unwrap()
    }

    /// A task on `branch` that has its branch and worktree and is in the state
    /// the `triggers` lead to.
    fn task_with_worktree(&mut self, branch: &str, triggers: &[Trigger]) -> Task {
        let task = self.task(branch);
        let base = self.base();
        worktree::create(self.repo.path(), &task, &base).unwrap();
        self.advance(task.id, triggers)
    }

    fn advance(&mut self, id: TaskId, triggers: &[Trigger]) -> Task {
        let mut task = self.store.task(id).unwrap();
        for &trigger in triggers {
            let change = StateChanged::new(task.state, trigger, "test".to_owned()).unwrap();
            task = self.store.change_state(id, change).unwrap();
        }
        task
    }

    fn clean(&mut self, task: &Task) -> Result<worktree::Cleaned, Error> {
        let base = self.base();
        worktree::clean(&mut self.store, self.repo.path(), task.id, &base)
    }

    fn branch_commit(&self, branch: &str) -> String {
        self.repo
            .git(&["rev-parse", &format!("refs/heads/{branch}")])
    }

    fn has_branch(&self, branch: &str) -> bool {
        !self
            .repo
            .git(&["for-each-ref", &format!("refs/heads/{branch}")])
            .is_empty()
    }

    fn lists_worktree(&self, path: &Path) -> bool {
        worktree_paths(self.repo.path()).contains(&path.canonicalize().unwrap())
    }

    /// The branches and the worktrees, as git lists them.
    fn refs_and_worktrees(&self) -> (String, String) {
        (
            self.repo.git(&["for-each-ref", "refs/heads"]),
            self.repo.git(&["worktree", "list", "--porcelain"]),
        )
    }
}

fn worktree_paths(repo: &Path) -> Vec<PathBuf> {
    git(repo, &["worktree", "list", "--porcelain"])
        .lines()
        .filter_map(|line| line.strip_prefix("worktree "))
        .map(|path| Path::new(path).canonicalize().unwrap())
        .collect()
}

#[test]
fn a_merged_branch_is_deleted_with_its_worktree() {
    let mut fixture = Fixture::new();
    let task = fixture.task_with_worktree("nook/1", &TO_PASSED);
    assert!(fixture.lists_worktree(&task.worktree));

    let cleaned = fixture.clean(&task).unwrap();

    assert_eq!(cleaned.outcome, Outcome::BranchDeleted);
    assert_eq!(cleaned.task.state, TaskState::Cleaned);
    assert_eq!(
        fixture.store.task(task.id).unwrap().state,
        TaskState::Cleaned
    );
    assert!(!task.worktree.exists());
    assert!(
        !worktree_paths(fixture.repo.path())
            .iter()
            .any(|path| path.ends_with("nook-1"))
    );
    assert!(!fixture.has_branch("nook/1"));
}

#[test]
fn an_unmerged_branch_is_kept_and_the_result_says_why() {
    let mut fixture = Fixture::new();
    let task = fixture.task_with_worktree("feature/x", &TO_PASSED);
    std::fs::write(task.worktree.join("work.txt"), "work").unwrap();
    git(&task.worktree, &["add", "-A"]);
    git(&task.worktree, &["commit", "-q", "-m", "agent work"]);
    let commit = fixture.branch_commit("feature/x");
    assert_ne!(commit, fixture.branch_commit("main"));

    let cleaned = fixture.clean(&task).unwrap();

    assert_eq!(
        cleaned.outcome,
        Outcome::BranchKept(KeptBecause::Unmerged {
            base: "main".to_owned()
        })
    );
    assert_eq!(cleaned.task.state, TaskState::Cleaned);
    assert!(cleaned.task.reason.contains("kept the branch"));
    assert!(cleaned.task.reason.contains("not merged into main"));
    assert!(!task.worktree.exists());
    assert!(
        !fixture
            .repo
            .git(&["worktree", "list", "--porcelain"])
            .contains("feature-x")
    );
    assert_eq!(fixture.branch_commit("feature/x"), commit);
}

#[test]
fn a_worktree_with_uncommitted_changes_is_not_removed() {
    let mut fixture = Fixture::new();
    let task = fixture.task_with_worktree("nook/1", &TO_FAILED);
    std::fs::write(task.worktree.join("nook.toml"), "changed").unwrap();
    std::fs::write(task.worktree.join("new.txt"), "new").unwrap();
    let before = fixture.refs_and_worktrees();

    let error = fixture.clean(&task).unwrap_err();

    assert!(
        matches!(error, Error::WorktreeDirty { .. }),
        "got {error:?}"
    );
    assert!(error.to_string().contains("uncommitted changes"));
    assert!(error.to_string().contains("new.txt"));
    assert_eq!(
        std::fs::read_to_string(task.worktree.join("nook.toml")).unwrap(),
        "changed"
    );
    assert_eq!(
        std::fs::read_to_string(task.worktree.join("new.txt")).unwrap(),
        "new"
    );
    assert_eq!(fixture.refs_and_worktrees(), before);
    assert_eq!(fixture.store.task(task.id).unwrap(), {
        let mut unchanged = task.clone();
        unchanged.state = TaskState::Failed;
        unchanged.reason = "test".to_owned();
        unchanged
    });
}

#[test]
fn cleaning_a_queued_task_cancels_it_for_good() {
    let mut fixture = Fixture::new();
    let branch = BranchName::parse(fixture.repo.path(), "nook/1").unwrap();
    let worktree = fixture.nook.task_worktree(&fixture.project, &branch);
    let task = fixture
        .store
        .create_task(|_| {
            TaskCreated::new(
                Trigger::RunAtLimit,
                branch.as_str().to_owned(),
                worktree.clone(),
                "at the limit".to_owned(),
            )
            .unwrap()
        })
        .unwrap();
    assert_eq!(task.state, TaskState::Queued);
    let before = fixture.refs_and_worktrees();

    let cleaned = fixture.clean(&task).unwrap();

    assert_eq!(cleaned.outcome, Outcome::Cancelled);
    assert_eq!(cleaned.task.state, TaskState::Cleaned);
    assert!(!fixture.has_branch("nook/1"));
    assert!(!worktree.exists());
    assert_eq!(fixture.refs_and_worktrees(), before);
    let error =
        StateChanged::new(TaskState::Cleaned, Trigger::SlotFreed, "go".to_owned()).unwrap_err();
    assert!(
        matches!(error, Error::InvalidTransition { .. }),
        "got {error:?}"
    );
    assert_eq!(
        fixture.store.task(task.id).unwrap().state,
        TaskState::Cleaned
    );
}

#[test]
fn a_running_task_cannot_be_cleaned() {
    let mut fixture = Fixture::new();
    let task = fixture.task_with_worktree("nook/1", &[Trigger::PreparationSucceeded]);
    assert_eq!(task.state, TaskState::Running);
    let commit = fixture.branch_commit("nook/1");
    let before = fixture.refs_and_worktrees();

    let error = fixture.clean(&task).unwrap_err();

    assert!(
        matches!(
            error,
            Error::InvalidTransition {
                from: Some(TaskState::Running),
                trigger: Trigger::Clean
            }
        ),
        "got {error:?}"
    );
    assert_eq!(fixture.store.task(task.id).unwrap(), task);
    assert_eq!(fixture.branch_commit("nook/1"), commit);
    assert!(task.worktree.is_dir());
    assert_eq!(fixture.refs_and_worktrees(), before);
}

#[test]
fn failed_and_error_worktrees_stay_until_cleaned() {
    let mut fixture = Fixture::new();
    let failed = fixture.task_with_worktree("nook/1", &TO_FAILED);
    let errored = fixture.task_with_worktree("nook/2", &TO_ERROR);
    assert_eq!(failed.state, TaskState::Failed);
    assert_eq!(errored.state, TaskState::Error);
    for task in [&failed, &errored] {
        assert!(task.worktree.is_dir());
        assert!(fixture.lists_worktree(&task.worktree));
    }

    for task in [&failed, &errored] {
        let cleaned = fixture.clean(task).unwrap();
        assert_eq!(cleaned.task.state, TaskState::Cleaned);
        assert!(!task.worktree.exists());
    }
    assert!(!fixture.has_branch("nook/1"));
    assert!(!fixture.has_branch("nook/2"));
}

#[test]
fn a_similar_branch_name_is_never_touched() {
    let mut fixture = Fixture::new();
    fixture.repo.branch("a-b");
    fixture.repo.write("later.txt", "later");
    fixture.repo.commit("move main on");
    let unrelated = fixture.branch_commit("a-b");
    assert_ne!(unrelated, fixture.branch_commit("main"));
    let task = fixture.task_with_worktree("a/b", &TO_PASSED);

    let cleaned = fixture.clean(&task).unwrap();

    assert_eq!(cleaned.outcome, Outcome::BranchDeleted);
    assert!(!fixture.has_branch("a/b"));
    assert_eq!(fixture.branch_commit("a-b"), unrelated);
}

#[test]
fn a_branch_that_existed_before_the_task_is_kept() {
    let mut fixture = Fixture::new();
    fixture.repo.branch("feature/x");
    let existing = fixture.branch_commit("feature/x");
    let task = fixture.task("feature/x");
    let base = fixture.base();
    let error = worktree::create(fixture.repo.path(), &task, &base).unwrap_err();
    assert!(matches!(error, Error::BranchExists { .. }), "got {error:?}");
    let task = fixture.advance(task.id, &TO_ERROR);
    let before = fixture.refs_and_worktrees();

    let cleaned = fixture.clean(&task).unwrap();

    assert_eq!(
        cleaned.outcome,
        Outcome::BranchKept(KeptBecause::WorktreeNotFound)
    );
    assert_eq!(cleaned.task.state, TaskState::Cleaned);
    assert_eq!(fixture.branch_commit("feature/x"), existing);
    assert_eq!(fixture.refs_and_worktrees(), before);
}

#[test]
fn an_unrelated_worktree_at_the_task_path_is_not_removed() {
    let mut fixture = Fixture::new();
    let task = fixture.task("nook/1");
    std::fs::create_dir_all(&task.worktree).unwrap();
    let base = fixture.base();
    let error = worktree::create(fixture.repo.path(), &task, &base).unwrap_err();
    assert!(
        matches!(error, Error::WorktreeExists { .. }),
        "got {error:?}"
    );
    let task = fixture.advance(task.id, &TO_ERROR);

    let cleaned = fixture.clean(&task).unwrap();

    assert_eq!(cleaned.outcome, Outcome::NothingFound);
    assert!(task.worktree.is_dir());
}

#[test]
fn a_worktree_deleted_by_hand_is_still_cleaned() {
    let mut fixture = Fixture::new();
    let task = fixture.task_with_worktree("nook/1", &TO_PASSED);
    std::fs::remove_dir_all(&task.worktree).unwrap();

    let cleaned = fixture.clean(&task).unwrap();

    assert_eq!(cleaned.outcome, Outcome::BranchDeleted);
    assert!(!fixture.has_branch("nook/1"));
    assert!(
        !fixture
            .repo
            .git(&["worktree", "list", "--porcelain"])
            .contains("nook-1")
    );
}

#[test]
fn a_cleaned_task_cannot_be_cleaned_again() {
    let mut fixture = Fixture::new();
    let task = fixture.task_with_worktree("nook/1", &TO_PASSED);
    fixture.clean(&task).unwrap();

    let error = fixture.clean(&task).unwrap_err();

    assert!(
        matches!(error, Error::InvalidTransition { .. }),
        "got {error:?}"
    );
}

#[test]
fn a_missing_base_branch_changes_nothing() {
    let mut fixture = Fixture::new();
    let task = fixture.task_with_worktree("nook/1", &TO_PASSED);
    let before = fixture.refs_and_worktrees();

    let error =
        worktree::clean(&mut fixture.store, fixture.repo.path(), task.id, "nope").unwrap_err();

    assert!(
        matches!(error, Error::BranchNotFound { .. }),
        "got {error:?}"
    );
    assert_eq!(fixture.refs_and_worktrees(), before);
    assert_eq!(fixture.store.task(task.id).unwrap(), task);
}
