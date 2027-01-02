use std::path::{Path, PathBuf};
use std::time::Duration;

use nook_core::Error;
use nook_core::records::config::{self};
use nook_core::records::store::EventStore;
use nook_core::records::task::{Seen, Task, TaskId, TaskState};
use nook_core::records::transition::Trigger;
use nook_core::repository::branch::{self, default_branch};
use nook_core::repository::project::ProjectName;
use nook_core::run::worktree::{self, KeptBecause, Outcome, Preparation, Teardown};
use nook_core::system::paths::NookDir;
use nook_core::system::supervisor::Supervisor;
use nook_protocol::event::{ChangesKept, Event, StateChanged, TaskCreated, WorktreeCreated};
use nook_test_support::{
    TempHome, TestRepo, git, run_until_stopped, system_path, waiter, worktree_paths,
};

const LONG: Duration = Duration::from_secs(60);

const MINIMAL: &str = r#"
[[agent]]
name = "fake"
command = "claude"

[[gate]]
name = "test"
command = "cargo test"
"#;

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
    home: TempHome,
}

impl Fixture {
    fn new() -> Self {
        let home = TempHome::new();
        let repo = TestRepo::init(home.path().join("work/repo"));
        repo.set_user().write_nook_toml(MINIMAL);
        repo.commit("add nook.toml");
        let nook = NookDir::new(home.nook_dir());
        let project: ProjectName = "app".parse().unwrap();
        let store = EventStore::create(&nook, &project).unwrap();
        Self {
            repo,
            nook,
            project,
            store,
            home,
        }
    }

    fn lock(&self) -> PathBuf {
        self.nook.project_lock(&self.project)
    }

    fn index(&self, task: &Task) -> PathBuf {
        self.nook.task_index(&self.project, task.id)
    }

    fn base(&self) -> String {
        default_branch(self.repo.path()).unwrap()
    }

    fn task(&mut self, branch: &str) -> Task {
        let branch = branch::parse(self.repo.path(), branch).unwrap();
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

    fn task_with_worktree(&mut self, branch: &str, triggers: &[Trigger]) -> Task {
        let task = self.task(branch);
        let base = self.base();
        let created = WorktreeCreated {
            base_commit: worktree::create(&self.lock(), self.repo.path(), &task, &base).unwrap(),
            contains: Vec::new(),
            from_github: None,
        };
        self.store
            .record_worktree_created(task.id, created)
            .unwrap();
        self.advance(task.id, triggers)
    }

    fn prepared_task(&mut self, copy: &[&str], shared: &[&str], setup: Option<&str>) -> Task {
        let task = self.task_with_worktree("nook/1", &[]);
        let config = config::Worktree {
            base: None,
            setup: setup.map(str::to_owned),
            setup_timeout: Duration::from_secs(60),
            copy: copy.iter().map(PathBuf::from).collect(),
            shared: shared.iter().map(PathBuf::from).collect(),
        };
        let supervisor = Supervisor::with_program(waiter());
        let logs = self.nook.task_logs(&self.project, task.id);
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("the runtime should start")
            .block_on(worktree::prepare(
                &supervisor,
                &mut self.store,
                Preparation {
                    nook: &self.nook,
                    task: &task,
                    project: &self.project,
                    repo: self.repo.path(),
                    config: &config,
                    earlier: None,
                    has_run: false,
                    environment: &[("PATH", system_path())].into_iter().collect(),
                    logs: &logs,
                },
                std::future::pending(),
            ))
            .unwrap();
        self.advance(task.id, &TO_FAILED)
    }

    fn assert_dirty(&mut self, task: &Task, changes: &str) {
        let before = self.refs_and_worktrees();
        let error = self.clean(task).unwrap_err();
        assert_eq!(
            error.to_string(),
            format!(
                "the worktree {} has uncommitted changes and was not removed:\n{changes}",
                task.worktree.display()
            )
        );
        assert_eq!(self.refs_and_worktrees(), before);
        assert_eq!(&self.store.task(task.id).unwrap(), task);
    }

    fn advance(&mut self, id: TaskId, triggers: &[Trigger]) -> Task {
        let mut task = self.store.task(id).unwrap();
        for &trigger in triggers {
            let change = StateChanged::new(task.state, trigger, "test".to_owned()).unwrap();
            task = self.store.change_state(id, change).unwrap();
        }
        task
    }

    fn clean(&mut self, task: &Task) -> Result<worktree::Ended<Outcome>, Error> {
        let base = self.base();
        let lock = self.lock();
        let index = self.index(task);
        let repo = self.repo.path();
        worktree::clean(&mut self.store, &lock, repo, index, task.id, &base, None)
    }

    /// In the teardown, `HOME` is the directory of the test.
    fn tear_down(&mut self, task: &Task, command: &str) -> Result<worktree::Ended<Outcome>, Error> {
        self.tear_down_within(task, command, LONG, &Supervisor::with_program(waiter()))
    }

    fn tear_down_within(
        &mut self,
        task: &Task,
        command: &str,
        timeout: Duration,
        supervisor: &Supervisor,
    ) -> Result<worktree::Ended<Outcome>, Error> {
        let teardown = Teardown {
            nook: &self.nook,
            supervisor,
            project: &self.project,
            config: Some(config::Teardown {
                command: command.replace("HOME", self.home.path().to_str().unwrap()),
                timeout,
            }),
            environment: [("PATH", system_path()), ("OWN", "from the project")]
                .into_iter()
                .collect(),
            logs: self.nook.task_logs(&self.project, task.id),
            is_empty: false.into(),
        };
        let (base, lock, index) = (self.base(), self.lock(), self.index(task));
        let (store, repo) = (&mut self.store, self.repo.path());
        let runtime = runtime();
        std::thread::scope(|scope| {
            let (done, ended) = tokio::sync::oneshot::channel::<()>();
            let cleaning = scope.spawn(|| {
                let _done = done;
                let _entered = runtime.enter();
                worktree::clean(store, &lock, repo, index, task.id, &base, Some(&teardown))
            });
            let _ = runtime.block_on(ended);
            cleaning.join().unwrap()
        })
    }

    fn seen(&self) -> Option<String> {
        std::fs::read_to_string(self.home.path().join("seen")).ok()
    }

    fn kept(&self) -> Vec<String> {
        let list = ["for-each-ref", "--format=%(refname)", "refs/nook"];
        let listed = self.repo.git(&list);
        listed.lines().map(str::to_owned).collect()
    }

    fn in_commit(&self, kept: &ChangesKept, file: &str) -> String {
        let file = format!("{}:{file}", kept.reference);
        self.repo.git(&["show", &file])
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

    fn refs_and_worktrees(&self) -> (String, String) {
        (
            self.repo.git(&["for-each-ref", "refs/heads"]),
            self.repo.git(&["worktree", "list", "--porcelain"]),
        )
    }
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("the runtime should start")
}

fn read(path: impl AsRef<Path>) -> String {
    std::fs::read_to_string(path).unwrap()
}

fn worktree_dirs(task: &Task) -> Vec<PathBuf> {
    std::fs::read_dir(task.worktree.parent().unwrap())
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect()
}

fn is_symlink(path: impl AsRef<Path>) -> bool {
    std::fs::symlink_metadata(path).unwrap().is_symlink()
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
        error
            .to_string()
            .contains("has uncommitted changes and was not removed:\n")
    );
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
fn cleaning_a_queued_task_cancels_it() {
    let mut fixture = Fixture::new();
    let branch = branch::parse(fixture.repo.path(), "nook/1").unwrap();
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
    assert_eq!(
        fixture.store.task(task.id).unwrap().state,
        TaskState::Cleaned
    );
}

/// Protects `docs/task-model.md#tasks-that-run-again`, rule 4.
#[test]
fn a_running_task_cannot_be_cleaned() {
    let mut fixture = Fixture::new();
    let task = fixture.task_with_worktree("nook/1", &[Trigger::PreparationSucceeded]);
    assert_eq!(task.state, TaskState::Running);
    let commit = fixture.branch_commit("nook/1");
    let before = fixture.refs_and_worktrees();

    let error = fixture.clean(&task).unwrap_err();

    assert_eq!(
        error.to_string(),
        "task 1 is running; only a waiting or queued task, or one that has ended and is not closed, can be cleaned"
    );
    assert_eq!(fixture.store.task(task.id).unwrap(), task);
    assert_eq!(fixture.branch_commit("nook/1"), commit);
    assert!(task.worktree.is_dir());
    assert_eq!(fixture.refs_and_worktrees(), before);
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
    let error = worktree::create(&fixture.lock(), fixture.repo.path(), &task, &base).unwrap_err();
    assert_eq!(
        error.to_string(),
        "the branch \"feature/x\" already exists, so the task was not started"
    );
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
    let error = worktree::create(&fixture.lock(), fixture.repo.path(), &task, &base).unwrap_err();
    assert_eq!(
        error.to_string(),
        format!(
            "{} already exists, so the task was not started",
            task.worktree.display()
        )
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

    assert_eq!(
        error.to_string(),
        "task 1 is cleaned; only a waiting or queued task, or one that has ended and is not closed, can be cleaned"
    );
}

/// Protects `docs/task-model.md#what-you-decide-is-about-the-run-that-you-saw`.
#[test]
fn a_task_that_ran_again_since_it_was_seen_is_not_cleaned() {
    let mut fixture = Fixture::new();
    let task = fixture.task_with_worktree("nook/1", &TO_PASSED);
    let before = fixture.refs_and_worktrees();
    let seen = Seen {
        task: task.id,
        run: Some(task.runs + 1),
    };

    let (base, lock, index) = (fixture.base(), fixture.lock(), fixture.index(&task));
    let repo = fixture.repo.path();
    let cleaned = worktree::clean(&mut fixture.store, &lock, repo, index, seen, &base, None);

    let error = cleaned.unwrap_err();
    assert!(matches!(error, Error::TaskRanAgain { .. }), "{error}");
    assert_eq!(fixture.refs_and_worktrees(), before);
}

#[test]
fn a_missing_base_branch_changes_nothing() {
    let mut fixture = Fixture::new();
    let task = fixture.task_with_worktree("nook/1", &TO_PASSED);
    let before = fixture.refs_and_worktrees();

    let (lock, index) = (fixture.lock(), fixture.index(&task));
    let error = worktree::clean(
        &mut fixture.store,
        &lock,
        fixture.repo.path(),
        index,
        task.id,
        "nope",
        None,
    )
    .unwrap_err();

    assert!(
        matches!(error, Error::BranchNotFound { .. }),
        "got {error:?}"
    );
    assert_eq!(fixture.refs_and_worktrees(), before);
    assert_eq!(fixture.store.task(task.id).unwrap(), task);
}

fn assert_prepared_files_go_with_the_worktree(gitignore: &str) {
    let mut fixture = Fixture::new();
    fixture.repo.write(".gitignore", gitignore);
    fixture.repo.commit("add .gitignore");
    fixture.repo.write(".env", "SECRET=1");
    fixture.repo.write("config/local.toml", "local");
    fixture.repo.write("target/debug/out", "built");
    let task = fixture.prepared_task(&["./.env", "config/local.toml"], &["target"], None);
    assert_eq!(
        git(
            &task.worktree,
            &["status", "--porcelain", "--untracked-files=all"]
        )
        .lines()
        .collect::<Vec<_>>(),
        ["?? .env", "?? config/local.toml", "?? target"]
    );

    let cleaned = fixture.clean(&task).unwrap();

    assert_eq!(cleaned.outcome, Outcome::BranchDeleted);
    assert_eq!(cleaned.task.state, TaskState::Cleaned);
    assert_eq!(worktree_dirs(&task), Vec::<PathBuf>::new());
    assert!(!fixture.has_branch("nook/1"));
    let repo = fixture.repo.path();
    assert_eq!(read(repo.join(".env")), "SECRET=1");
    assert_eq!(read(repo.join("config/local.toml")), "local");
    assert_eq!(read(repo.join("target/debug/out")), "built");
}

#[test]
fn untracked_prepared_files_are_removed_with_the_worktree() {
    assert_prepared_files_go_with_the_worktree("");
}

#[test]
fn a_shared_link_that_a_directory_pattern_does_not_ignore_is_removed() {
    assert_prepared_files_go_with_the_worktree("target/\n");
}

#[test]
fn another_untracked_file_keeps_the_prepared_files() {
    let mut fixture = Fixture::new();
    fixture.repo.write("config/local.toml", "local");
    fixture.repo.write("target/out", "built");
    let task = fixture.prepared_task(&["config/local.toml"], &["target"], None);
    // Git would report the directory of a prepared file as a whole.
    std::fs::write(task.worktree.join("config/new.txt"), "new").unwrap();

    fixture.assert_dirty(&task, "?? config/new.txt");

    assert_eq!(read(task.worktree.join("config/new.txt")), "new");
    assert_eq!(read(task.worktree.join("config/local.toml")), "local");
    assert!(is_symlink(task.worktree.join("target")));
    assert_eq!(worktree_dirs(&task), std::slice::from_ref(&task.worktree));
}

#[test]
fn a_changed_copy_that_the_branch_tracks_is_not_removed() {
    let mut fixture = Fixture::new();
    fixture.repo.write("settings.toml", "original");
    fixture.repo.commit("track the settings");
    let task = fixture.prepared_task(&["settings.toml"], &[], None);
    std::fs::write(task.worktree.join("settings.toml"), "changed").unwrap();

    fixture.assert_dirty(&task, " M settings.toml");

    assert_eq!(read(task.worktree.join("settings.toml")), "changed");
}

#[test]
fn a_directory_in_place_of_a_shared_link_is_not_removed() {
    let mut fixture = Fixture::new();
    fixture.repo.write("target/out", "built");
    let task = fixture.prepared_task(&[], &["target"], None);
    let target = task.worktree.join("target");
    std::fs::remove_file(&target).unwrap();
    std::fs::create_dir(&target).unwrap();
    std::fs::write(target.join("work.txt"), "work").unwrap();

    fixture.assert_dirty(&task, "?? target/work.txt");

    assert_eq!(read(target.join("work.txt")), "work");
}

#[test]
fn control_characters_in_the_name_of_a_changed_file_are_not_printed() {
    let mut fixture = Fixture::new();
    let task = fixture.task_with_worktree("nook/1", &TO_FAILED);
    std::fs::write(task.worktree.join("a\nb\u{1b}[2J"), "x").unwrap();

    fixture.assert_dirty(&task, "?? a?b?[2J");
}

#[test]
fn an_edited_untracked_copy_is_not_removed() {
    let mut fixture = Fixture::new();
    fixture.repo.write(".env", "SECRET=1");
    let task = fixture.prepared_task(&[".env"], &[], None);
    std::fs::write(task.worktree.join(".env"), "SECRET=2").unwrap();

    fixture.assert_dirty(&task, "?? .env");

    assert_eq!(read(task.worktree.join(".env")), "SECRET=2");
}

#[test]
fn a_copy_stays_removable_when_the_original_changes() {
    let mut fixture = Fixture::new();
    fixture.repo.write(".env", "SECRET=1");
    let task = fixture.prepared_task(&[".env"], &[], None);
    fixture.repo.write(".env", "SECRET=2");

    let cleaned = fixture.clean(&task).unwrap();

    assert_eq!(cleaned.task.state, TaskState::Cleaned);
    assert!(!task.worktree.exists());
    assert_eq!(read(fixture.repo.path().join(".env")), "SECRET=2");
}

#[test]
fn a_copy_that_setup_changed_is_removed() {
    let mut fixture = Fixture::new();
    fixture.repo.write(".env", "PORT=");
    let task = fixture.prepared_task(&[".env"], &[], Some("echo 4001 >> .env"));
    assert_eq!(read(task.worktree.join(".env")), "PORT=4001\n");

    let cleaned = fixture.clean(&task).unwrap();

    assert_eq!(cleaned.task.state, TaskState::Cleaned);
    assert!(!task.worktree.exists());
}

#[test]
fn prepared_files_are_put_back_when_git_refuses_to_remove_the_worktree() {
    let mut fixture = Fixture::new();
    fixture.repo.write(".env", "SECRET=1");
    fixture.repo.write("target/out", "built");
    let task = fixture.prepared_task(&[".env"], &["target"], None);
    let worktree = task.worktree.to_str().unwrap();
    fixture.repo.git(&["worktree", "lock", worktree]);

    let error = fixture.clean(&task).unwrap_err();

    let message = error.to_string();
    let failed = format!("git worktree remove {worktree} failed: ");
    assert!(message.starts_with(&failed), "{message}");
    assert!(
        message.contains("cannot remove a locked working tree"),
        "{message}"
    );
    assert_eq!(fixture.store.task(task.id).unwrap(), task);
    assert_eq!(read(task.worktree.join(".env")), "SECRET=1");
    assert!(is_symlink(task.worktree.join("target")));
    assert_eq!(worktree_dirs(&task), std::slice::from_ref(&task.worktree));

    fixture.repo.git(&["worktree", "unlock", worktree]);
    fixture.clean(&task).unwrap();
    assert!(!task.worktree.exists());
}

#[test]
fn the_teardown_runs_in_the_worktree_with_the_variables_of_the_task() {
    let mut fixture = Fixture::new();
    fixture.repo.write(".env", "SECRET=1");
    let task = fixture.prepared_task(&[".env"], &[], None);

    let command = "echo $NOOK_TASK_ID $NOOK_PROJECT $NOOK_BRANCH $OWN $(cat .env) > HOME/seen; \
                   test \"$PWD\" -ef \"$NOOK_WORKTREE\" && echo printed";
    let cleaned = fixture.tear_down(&task, command).unwrap();

    let seen = "1 app nook/1 from the project SECRET=1\n";
    assert_eq!(fixture.seen().as_deref(), Some(seen));
    assert_eq!(cleaned.outcome, Outcome::BranchDeleted);
    assert_eq!(cleaned.teardown_failure, None);
    let reason = "removed the worktree and deleted the merged branch";
    assert_eq!(cleaned.task.reason, reason);
    assert_eq!(worktree_dirs(&task), Vec::<PathBuf>::new());
    assert!(!fixture.has_branch("nook/1"));
    let logs = fixture.nook.task_logs(&fixture.project, task.id);
    assert_eq!(read(logs.join("teardown.stdout")), "printed\n");
}

#[test]
fn the_worktree_goes_away_although_the_teardown_fails_or_takes_too_long() {
    let endless = run_until_stopped();
    let short = Duration::from_secs(1);
    for (command, timeout, failure) in [
        (
            "exit 3",
            LONG,
            "the teardown exited with code 3, see its log",
        ),
        (
            &*endless,
            short,
            "the teardown did not finish in 1s, see its log",
        ),
    ] {
        let mut fixture = Fixture::new();
        let task = fixture.task_with_worktree("nook/1", &TO_PASSED);

        let supervisor = Supervisor::with_program(waiter());
        let cleaned = fixture.tear_down_within(&task, command, timeout, &supervisor);

        let cleaned = cleaned.unwrap();
        assert_eq!(cleaned.outcome, Outcome::BranchDeleted);
        assert_eq!(cleaned.teardown_failure.as_deref(), Some(failure));
        let reason = format!("removed the worktree and deleted the merged branch ({failure})");
        assert_eq!(cleaned.task.reason, reason);
        assert!(!task.worktree.exists());
        assert!(!fixture.has_branch("nook/1"));
    }
}

/// Nobody can tell who changed it, so this goes for a change by a person too. Protects
/// `docs/task-model.md#what-changes-while-a-task-is-closed`.
#[test]
fn what_changes_during_the_teardown_is_in_a_commit_of_its_own() {
    let mut fixture = Fixture::new();
    let task = fixture.task_with_worktree("nook/1", &TO_PASSED);
    let head = fixture.branch_commit("nook/1");

    let cleaned = fixture.tear_down(&task, "echo mine > new; echo changed > nook.toml");

    let cleaned = cleaned.unwrap();
    assert_eq!(cleaned.outcome, Outcome::BranchDeleted);
    assert_eq!(worktree_dirs(&task), Vec::<PathBuf>::new());
    let [kept] = &cleaned.kept[..] else {
        panic!("{:?}", cleaned.kept);
    };
    assert_eq!(fixture.in_commit(kept, "new"), "mine");
    assert_eq!(fixture.in_commit(kept, "nook.toml"), "changed");
    let parent = format!("{}^", kept.commit);
    assert_eq!(fixture.repo.git(&["rev-parse", &parent]), head);
    assert_eq!(fixture.kept(), std::slice::from_ref(&kept.reference));
    assert!(kept.reference.starts_with("refs/nook/kept/1/"));
    let events = fixture.store.events(task.id).unwrap();
    let recorded = Event::ChangesKept(kept.clone());
    let at = |event: &dyn Fn(&Event) -> bool| events.iter().position(|it| event(&it.event));
    let closed =
        |event: &Event| matches!(event, Event::StateChanged(it) if it.to == TaskState::Cleaned);
    assert!(at(&|event| *event == recorded).unwrap() < at(&closed).unwrap());
}

#[test]
fn a_teardown_that_changes_nothing_or_deletes_the_worktree_leaves_no_commit() {
    for command in [
        "true",
        "echo left > ignored",
        "git checkout -q -b other",
        "rm -r \"$NOOK_WORKTREE\"",
        // Git tells of changes then, but every file is as in the last commit.
        "git rm -q --cached nook.toml",
        "rm \"$(git rev-parse --git-dir)/index\"",
    ] {
        let mut fixture = Fixture::new();
        fixture.repo.write(".gitignore", "ignored\n");
        fixture.repo.commit("ignore a file");
        let task = fixture.task_with_worktree("nook/1", &TO_PASSED);

        let cleaned = fixture.tear_down(&task, command).unwrap();

        assert_eq!(cleaned.outcome, Outcome::BranchDeleted, "{command}");
        assert_eq!(cleaned.kept, [], "{command}");
        assert_eq!(fixture.kept(), Vec::<String>::new(), "{command}");
        assert_eq!(worktree_dirs(&task), Vec::<PathBuf>::new(), "{command}");
        let listed = fixture.repo.git(&["worktree", "list", "--porcelain"]);
        assert!(!listed.contains("nook-1"), "{listed}");
    }
}

/// Protects `docs/task-model.md#what-changes-while-a-task-is-closed`.
#[test]
fn what_git_ignored_before_the_teardown_is_in_no_commit() {
    const SECRET: &str = "TOKEN=do-not-keep-this";

    let without_rule = "git rm -q --cached .gitignore; rm .gitignore";
    for command in [
        "git checkout -q --detach main".to_owned(),
        without_rule.to_owned(),
        "echo '!*' > .gitignore".to_owned(),
        format!("{without_rule}; echo {SECRET} > private/new"),
        // Git has a commit with another file of that name.
        "git checkout -q --detach; git reset -q tracked; rm .gitignore".to_owned(),
    ] {
        let mut fixture = Fixture::new();
        fixture.repo.git(&["checkout", "-q", "-b", "tracked"]);
        fixture.repo.write("own.env", "TOKEN=example");
        fixture.repo.commit("add an example");
        fixture.repo.git(&["checkout", "-q", "main"]);
        let task = fixture.task_with_worktree("nook/1", &TO_PASSED);
        let worktree = TestRepo::at(&task.worktree);
        worktree.write(".gitignore", "own.env\nprivate/\n");
        worktree.commit("ignore what is private");
        worktree.write("own.env", SECRET);
        worktree.write("private/key", SECRET);

        let command = format!("{command}; echo mine > new");
        let cleaned = fixture.tear_down(&task, &command).unwrap();

        let [kept] = &cleaned.kept[..] else {
            panic!("{command}: {:?}", cleaned.kept);
        };
        assert_eq!(fixture.in_commit(kept, "new"), "mine", "{command}");
        let files = ["ls-tree", "-r", "--name-only", &kept.commit];
        let files = fixture.repo.git(&files);
        assert!(!files.contains("private"), "{command}: {files}");
        let all = ["cat-file", "--batch-all-objects", "--batch"];
        let all = fixture.repo.git(&all);
        assert!(!all.contains(SECRET), "{command}");
        assert!(!task.worktree.exists());
    }
}

/// It is only the teardown that gives the secret to Git then.
#[test]
fn what_git_ignored_before_is_in_no_commit_also_if_the_teardown_adds_it() {
    for command in ["true", "echo more > own.env", "rm own.env"] {
        let mut fixture = Fixture::new();
        fixture.repo.write(".gitignore", "own.env\n");
        fixture.repo.commit("ignore a file");
        let task = fixture.task_with_worktree("nook/1", &TO_PASSED);
        TestRepo::at(&task.worktree).write("own.env", "TOKEN=1");

        let command = format!("git add --force own.env; {command}");
        let cleaned = fixture.tear_down(&task, &command).unwrap();

        assert_eq!(cleaned.kept, [], "{command}");
        assert_eq!(cleaned.outcome, Outcome::BranchDeleted, "{command}");
    }
}

/// Protects `docs/task-model.md#what-changes-while-a-task-is-closed`.
#[test]
fn a_change_that_git_was_told_not_to_look_at_is_kept_too() {
    for option in ["--assume-unchanged", "--skip-worktree"] {
        let mut fixture = Fixture::new();
        let task = fixture.task_with_worktree("nook/1", &TO_PASSED);

        let command = format!("git update-index {option} nook.toml; echo changed > nook.toml");
        let cleaned = fixture.tear_down(&task, &command).unwrap();

        let [kept] = &cleaned.kept[..] else {
            panic!("{option}: {:?}", cleaned.kept);
        };
        assert_eq!(fixture.in_commit(kept, "nook.toml"), "changed");
    }
}

#[test]
fn a_copy_of_nook_is_kept_only_if_it_changed_during_the_teardown() {
    let mut fixture = Fixture::new();
    fixture.repo.write(".env", "SECRET=1");
    fixture.repo.write("local.toml", "as it was");
    let task = fixture.prepared_task(&[".env", "local.toml"], &[], Some("echo x > made"));

    let cleaned = fixture
        .tear_down(&task, "echo edited > local.toml")
        .unwrap();

    let [kept] = &cleaned.kept[..] else {
        panic!("{:?}", cleaned.kept);
    };
    assert_eq!(fixture.in_commit(kept, "local.toml"), "edited");
    let files = ["ls-tree", "--name-only", &kept.commit];
    assert_eq!(fixture.repo.git(&files), "local.toml\nnook.toml");
}

#[test]
fn a_commit_that_is_made_during_the_teardown_stays() {
    const COMMITS: &str = "git -c user.name=a -c user.email=a@example.com commit -q --allow-empty";

    let mut fixture = Fixture::new();
    let task = fixture.task_with_worktree("nook/1", &TO_PASSED);
    let cleaned = fixture.tear_down(&task, &format!("{COMMITS} -m mine"));
    let unmerged = KeptBecause::Unmerged {
        base: "main".to_owned(),
    };
    assert_eq!(cleaned.unwrap().outcome, Outcome::BranchKept(unmerged));
    let subject = ["log", "-1", "--format=%s", "nook/1"];
    assert_eq!(fixture.repo.git(&subject), "mine");

    let mut fixture = Fixture::new();
    let task = fixture.task_with_worktree("nook/1", &TO_PASSED);
    let command = format!("git checkout -q --detach; {COMMITS} -m mine");
    let cleaned = fixture.tear_down(&task, &command).unwrap();
    assert_eq!(cleaned.outcome, Outcome::BranchDeleted);
    let subject = ["log", "-1", "--format=%s", &cleaned.kept[0].reference];
    assert_eq!(fixture.repo.git(&subject), "mine");
}

/// Each of them is a change that the commit would not have.
#[test]
fn a_worktree_with_a_change_that_cannot_be_kept_stays_after_the_teardown() {
    for (command, why) in [
        (
            "git init -q own; git -C own -c user.name=a -c user.email=a@example.com commit -q \
             --allow-empty -m mine",
            "own is a git repository of its own",
        ),
        (
            "echo staged > new; git add new; rm new",
            "changes are only staged there",
        ),
        (
            "git checkout -q --detach; git -c user.name=a -c user.email=a@example.com commit -q \
             --allow-empty -m mine; git checkout -q nook/1",
            "was made there without a branch",
        ),
    ] {
        let mut fixture = Fixture::new();
        let task = fixture.task_with_worktree("nook/1", &TO_PASSED);

        let error = fixture.tear_down(&task, command).unwrap_err().to_string();

        assert!(error.contains(why), "{error}");
        assert!(
            error.contains("; the teardown has run already, "),
            "{error}"
        );
        assert_eq!(fixture.store.task(task.id).unwrap(), task);
        assert_eq!(fixture.kept(), Vec::<String>::new());
        assert!(task.worktree.exists());
    }
}

#[test]
fn the_teardown_does_not_run_for_a_task_that_stays_or_never_ran() {
    let mut fixture = Fixture::new();
    let task = fixture.task_with_worktree("nook/1", &TO_PASSED);
    std::fs::write(task.worktree.join("work"), "").unwrap();
    let error = fixture.tear_down(&task, "touch HOME/seen").unwrap_err();
    assert!(error.to_string().contains("uncommitted"), "{error}");
    assert_eq!(fixture.seen(), None);

    let mut fixture = Fixture::new();
    let task = fixture.task_with_worktree("nook/1", &TO_PASSED);
    let worktree = task.worktree.to_str().unwrap();
    fixture.repo.git(&["worktree", "lock", worktree]);
    let error = fixture.tear_down(&task, "touch HOME/seen").unwrap_err();
    assert!(error.to_string().contains("it is locked"), "{error}");
    assert_eq!(fixture.seen(), None);
    assert!(task.worktree.exists());

    let mut fixture = Fixture::new();
    let branch = branch::parse(fixture.repo.path(), "nook/1").unwrap();
    let worktree = fixture.nook.task_worktree(&fixture.project, &branch);
    let queued = fixture.store.create_task(|_| {
        let (branch, reason) = (branch.as_str().to_owned(), "queue".to_owned());
        TaskCreated::new(Trigger::RunAtLimit, branch, worktree, reason).unwrap()
    });
    let cleaned = fixture.tear_down(&queued.unwrap(), "touch HOME/seen");
    let cleaned = cleaned.unwrap();
    assert_eq!(cleaned.outcome, Outcome::Cancelled);
    assert_eq!(cleaned.teardown_failure, None);
    assert_eq!(fixture.seen(), None);
}

/// The commits of a submodule can be nowhere else. Protects
/// `docs/security-model.md#what-nook-protects`, "A commit that is only in a submodule keeps the
/// worktree, too."
#[test]
fn a_commit_that_is_only_in_a_submodule_refuses_before_and_after_the_teardown() {
    let mut fixture = Fixture::new();
    let remote = TestRepo::init(fixture.home.path().join("remote"));
    let task = fixture.task_with_worktree("nook/1", &TO_PASSED);
    let module = TestRepo::init(task.worktree.join("module"));
    module.write("code", "x\n");
    let commit = module.commit("only here");
    let submodule = format!("160000,{commit},module");
    let add = ["update-index", "--add", "--cacheinfo", &submodule];
    git(&task.worktree, &add);
    git(&task.worktree, &["commit", "-q", "-m", "add a submodule"]);
    let refused = |fixture: &mut Fixture, command: &str, commit: &str| {
        let error = fixture.tear_down(&task, command).unwrap_err().to_string();
        let says = format!("because the submodule module has the commit {commit}, ");
        assert!(error.contains(&says), "{error}");
        assert_eq!(fixture.store.task(task.id).unwrap(), task);
        error.contains("; the teardown has run already, ")
    };
    assert!(!refused(&mut fixture, "touch HOME/seen", &commit));
    assert_eq!(fixture.seen(), None);

    // An agent of Nook that runs this test cannot push to `origin`, see `no_push`.
    let url = remote.path().to_str().unwrap();
    module.git(&["remote", "add", "library", url]);
    let push = |commit: &str, branch: &str| {
        let to = format!("{commit}:refs/heads/{branch}");
        module.git(&["push", "-q", "library", &to]);
    };
    push(&commit, "first");
    let late = ["commit-tree", "HEAD^{tree}", "-p", "HEAD", "-m", "late"];
    let late = module.git(&late);
    // Nook deletes the temporary files of the task too, so a copy there proves nothing.
    let command = format!(
        "echo ran >> HOME/seen; git -C module branch late {late}; \
         git init -q --bare \"$TMPDIR/copy\"; git -C module remote add copy \"$TMPDIR/copy\"; \
         git -C module push -q copy late; exit 3"
    );
    assert!(refused(&mut fixture, &command, &late));
    module.git(&["rev-parse", "refs/remotes/copy/late"]);
    assert!(!refused(&mut fixture, &command, &late));
    assert_eq!(fixture.seen().as_deref(), Some("ran\n"));

    push(&late, "second");
    let command = "echo again >> HOME/seen; rm -r module; echo left > new";
    let ended = fixture.tear_down(&task, command).unwrap();
    assert_eq!(ended.task.state, TaskState::Cleaned);
    assert_eq!(fixture.seen().as_deref(), Some("ran\nagain\n"));
    assert_eq!(worktree_dirs(&task), Vec::<PathBuf>::new());
}

#[test]
fn a_submodule_that_is_filled_in_during_the_teardown_is_looked_at_too() {
    let mut fixture = Fixture::new();
    let task = fixture.task_with_worktree("nook/1", &TO_PASSED);
    let submodule = format!("160000,{},module", "1".repeat(40));
    let add = ["update-index", "--add", "--cacheinfo", &submodule];
    git(&task.worktree, &add);
    git(&task.worktree, &["commit", "-q", "-m", "add a submodule"]);
    std::fs::create_dir(task.worktree.join("module")).unwrap();

    let command = "git init -q module; git -C module -c user.name=a -c user.email=a@example.com \
                   commit -q --allow-empty -m late";
    let error = fixture.tear_down(&task, command).unwrap_err().to_string();

    let late = git(&task.worktree.join("module"), &["rev-parse", "HEAD"]);
    let says = format!(
        "because the submodule module has the commit {}, ",
        late.trim()
    );
    assert!(error.contains(&says), "{error}");
    assert!(
        error.contains("; the teardown has run already, "),
        "{error}"
    );
    assert_eq!(fixture.store.task(task.id).unwrap(), task);
}

#[test]
fn a_worktree_that_is_gone_is_cleaned_and_the_teardown_is_missed() {
    let mut fixture = Fixture::new();
    let task = fixture.task_with_worktree("nook/1", &TO_PASSED);
    std::fs::remove_dir_all(&task.worktree).unwrap();

    let cleaned = fixture.tear_down(&task, "touch HOME/seen").unwrap();

    let failure =
        "the teardown did not run this time, because the directory of the worktree was gone";
    assert_eq!(cleaned.teardown_failure.as_deref(), Some(failure));
    assert_eq!(cleaned.outcome, Outcome::BranchDeleted);
    assert_eq!(fixture.seen(), None);
}

/// Protects `docs/task-model.md#what-changes-while-a-task-is-closed`.
#[test]
fn a_task_is_cleaned_although_a_program_made_the_directory_of_its_worktree_again() {
    let mut fixture = Fixture::new();
    let task = fixture.task_with_worktree("nook/1", &TO_PASSED);
    // As if nook had been killed right after it moved the worktree away.
    let temporary = fixture.nook.task_tmp(&fixture.project, task.id);
    std::fs::create_dir_all(&temporary).unwrap();
    std::fs::rename(&task.worktree, temporary.join(".nook-left-1")).unwrap();
    std::fs::create_dir(&task.worktree).unwrap();
    std::fs::write(task.worktree.join("other"), "theirs").unwrap();

    let cleaned = fixture.tear_down(&task, "touch HOME/seen").unwrap();

    let why = KeptBecause::WorktreeNotFound;
    assert_eq!(cleaned.outcome, Outcome::BranchKept(why));
    let left = cleaned.left.unwrap();
    assert!(left.contains("Git no longer knows it"), "{left}");
    assert_eq!(read(task.worktree.join("other")), "theirs");
    assert_eq!(fixture.seen(), None);
}

#[test]
fn a_worktree_whose_disk_is_away_is_not_cleaned() {
    let mut fixture = Fixture::new();
    let task = fixture.task_with_worktree("nook/1", &TO_PASSED);
    std::fs::write(task.worktree.join("note"), "mine").unwrap();
    let away = fixture.home.path().join("away");
    std::fs::rename(&task.worktree, &away).unwrap();
    let disk = fixture.home.path().join("disk");
    std::os::unix::fs::symlink(disk, &task.worktree).unwrap();
    let before = fixture.refs_and_worktrees();

    let refused = fixture.clean(&task).unwrap_err().to_string();

    let worktree = task.worktree.display();
    let says = format!(
        "the worktree {worktree} was not removed, because nobody can tell what is not committed \
         in it: the link {worktree} cannot be followed: "
    );
    assert!(refused.starts_with(&says), "{refused}");
    assert_eq!(fixture.refs_and_worktrees(), before);
    assert_eq!(fixture.store.task(task.id).unwrap(), task);

    std::fs::remove_file(&task.worktree).unwrap();
    std::fs::rename(&away, &task.worktree).unwrap();
    let refused = fixture.clean(&task).unwrap_err().to_string();
    assert!(refused.contains("note"), "{refused}");
    std::fs::remove_file(task.worktree.join("note")).unwrap();
    let cleaned = fixture.clean(&task).unwrap();
    assert_eq!(cleaned.outcome, Outcome::BranchDeleted);
}

#[test]
fn a_task_stays_if_the_daemon_stops_before_its_teardown_has_ended() {
    let mut fixture = Fixture::new();
    let task = fixture.task_with_worktree("nook/1", &TO_PASSED);
    let before = fixture.refs_and_worktrees();
    let supervisor = Supervisor::with_program(waiter());
    runtime().block_on(supervisor.shutdown()).unwrap();

    let error = fixture.tear_down_within(&task, "touch HOME/seen", LONG, &supervisor);

    let error = error.unwrap_err().to_string();
    assert!(error.contains("stopping"), "{error}");
    assert_eq!(fixture.refs_and_worktrees(), before);
    assert_eq!(fixture.store.task(task.id).unwrap(), task);
    assert!(task.worktree.exists());

    fixture.tear_down(&task, "touch HOME/seen").unwrap();
    assert!(fixture.seen().is_some());
}

/// A teardown that deletes a rule can run again. Protects
/// `docs/task-model.md#what-changes-while-a-task-is-closed`.
#[test]
fn a_clean_after_a_teardown_that_kept_the_worktree_goes_by_what_git_ignored_before_it() {
    for command in ["true", "git add --force own.env; rm own.env"] {
        let mut fixture = Fixture::new();
        let rules = fixture.repo.path().join(".git/info/exclude");
        std::fs::create_dir_all(rules.parent().unwrap()).unwrap();
        std::fs::write(&rules, "own.env\n").unwrap();
        let task = fixture.task_with_worktree("nook/1", &TO_PASSED);
        TestRepo::at(&task.worktree).write("own.env", "TOKEN=1");
        let first = format!(
            "rm '{}'; git init -q own; git -C own -c user.name=a -c user.email=a@example.com \
             commit -q --allow-empty -m own; {command}",
            rules.display()
        );
        let refused = fixture.tear_down(&task, &first).unwrap_err().to_string();
        assert!(refused.contains("own is a git repository"), "{refused}");
        std::fs::remove_dir_all(task.worktree.join("own")).unwrap();

        let cleaned = fixture.tear_down(&task, "echo late > new").unwrap();

        let [kept] = &cleaned.kept[..] else {
            panic!("{command}: {:?}", cleaned.kept);
        };
        let files = ["ls-tree", "--name-only", &kept.commit];
        assert_eq!(fixture.repo.git(&files), "new\nnook.toml", "{command}");
        assert!(!task.worktree.exists());
    }
}

/// So Git has the time limit of a step, and the next daemon finds what one leaves that dies.
#[test]
fn what_keeps_the_changes_runs_as_a_step() {
    let mut fixture = Fixture::new();
    let group = fixture.home.path().join("group");
    let filter = format!("ps -o pgid= -p $$ > '{}'; cat", group.display());
    fixture.repo.git(&["config", "filter.slow.clean", &filter]);
    let task = fixture.task_with_worktree("nook/1", &TO_PASSED);

    let command = "echo '* filter=slow' > .gitattributes; echo late > new";
    let cleaned = fixture.tear_down(&task, command).unwrap();

    assert_eq!(cleaned.kept.len(), 1);
    let group = std::fs::read_to_string(group).unwrap();
    let group: u32 = group.trim().parse().unwrap();
    let events = fixture.store.events(task.id).unwrap();
    let is_it = |event: &Event| matches!(event, Event::ProcessGroupStarted(it) if it.pgid == group);
    assert!(events.iter().any(|it| is_it(&it.event)), "{group}");
}
