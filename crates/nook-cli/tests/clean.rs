//! Tests of `nook task clean`, through the binary and the daemon.

mod common;

use std::path::PathBuf;
use std::process::Output;

use common::{LONG, StopDaemon};
use nook_core::paths::NookDir;
use nook_core::project::ProjectName;
use nook_core::store::EventStore;
use nook_core::task::{TaskId, TaskState};
use nook_test_support::{FakeAgent, Step, TempHome, TestRepo, wait_until};

/// The registered project `app` with one slot and a check that passes.
struct Fixture {
    home: TempHome,
    repo: TestRepo,
}

impl Fixture {
    fn new(agent: &FakeAgent) -> Self {
        let home = TempHome::new();
        let agent = agent.write_to(home.path());
        let repo = TestRepo::init(home.path().join("repo"));
        repo.git(&["config", "user.name", "Dev"]);
        repo.git(&["config", "user.email", "dev@example.com"]);
        repo.write_nook_toml(&format!(
            "max_parallel = 1\n[[agent]]\nname = \"fake\"\ncommand = \"{}\"\n\
             [[gate]]\nname = \"test\"\ncommand = \"true\"\n",
            agent.path().display()
        ));
        repo.commit("initial commit");
        home.register_project("app", repo.path());
        Self { home, repo }
    }

    fn nook(&self, args: &[&str]) -> Output {
        self.home
            .command(env!("CARGO_BIN_EXE_nook"))
            .args(args)
            .current_dir(self.repo.path())
            .output()
            .expect("nook should run")
    }

    /// Runs nook, which must succeed, and returns what it printed.
    fn nook_ok(&self, args: &[&str]) -> String {
        let output = self.nook(args);
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).expect("the output is UTF-8")
    }

    fn state(&self, id: u64) -> TaskState {
        EventStore::open(&NookDir::new(self.home.nook_dir()), &project())
            .expect("the store should open")
            .task(TaskId::new(id).expect("the ID is valid"))
            .expect("the task should be read")
            .state
    }

    fn worktree(&self, id: u64) -> PathBuf {
        self.home
            .nook_dir()
            .join(format!("worktrees/app/nook-{id}"))
    }

    /// The task branches that exist.
    fn branches(&self) -> String {
        self.repo
            .git(&["branch", "--list", "nook/*", "--format=%(refname:short)"])
    }
}

fn project() -> ProjectName {
    "app".parse().expect("the name is valid")
}

#[test]
fn a_passed_task_loses_its_worktree_and_its_merged_branch() {
    let fixture = Fixture::new(&FakeAgent::new().write("added", "x\n"));
    let _stop = StopDaemon(&fixture.home);
    fixture.nook_ok(&["run", "a prompt", "--wait"]);
    assert_eq!(fixture.state(1), TaskState::Passed);
    fixture.repo.git(&["merge", "--quiet", "nook/1"]);
    assert!(fixture.worktree(1).exists());

    let stdout = fixture.nook_ok(&["task", "clean", "1"]);

    assert_eq!(
        stdout,
        format!(
            "cleaned task 1\nremoved the worktree {}\n\
             deleted the branch nook/1, which was merged\n",
            fixture.worktree(1).display()
        )
    );
    assert_eq!(fixture.state(1), TaskState::Cleaned);
    assert!(!fixture.worktree(1).exists());
    assert_eq!(fixture.branches(), "");
}

#[test]
fn a_branch_with_unmerged_commits_is_kept() {
    let fixture = Fixture::new(&FakeAgent::new().write("added", "x\n"));
    let _stop = StopDaemon(&fixture.home);
    fixture.nook_ok(&["run", "a prompt", "--wait"]);
    let base = fixture.repo.git(&["branch", "--show-current"]);

    let stdout = fixture.nook_ok(&["task", "clean", "1"]);

    assert_eq!(
        stdout,
        format!(
            "cleaned task 1\nremoved the worktree {}\n\
             kept the branch nook/1, which has commits not merged into {base}\n",
            fixture.worktree(1).display()
        )
    );
    assert_eq!(fixture.state(1), TaskState::Cleaned);
    assert!(!fixture.worktree(1).exists());
    assert_eq!(fixture.repo.git(&["show", "nook/1:added"]), "x");
}

#[test]
fn the_name_of_a_branch_cannot_control_the_terminal() {
    let fixture = Fixture::new(&FakeAgent::new().write("added", "x\n"));
    fixture.repo.git(&["branch", "-m", "main\u{202e}x"]);
    fixture.repo.git(&[
        "symbolic-ref",
        "refs/remotes/origin/HEAD",
        "refs/remotes/origin/main\u{202e}x",
    ]);
    let _stop = StopDaemon(&fixture.home);

    let started = fixture.nook_ok(&["run", "a prompt", "--wait", "--branch", "fix\u{9b}2J"]);
    let cleaned = fixture.nook_ok(&["task", "clean", "1"]);

    assert!(
        started.starts_with("started task 1 on the branch fix\\u{9b}2J\n"),
        "{started}"
    );
    assert!(
        cleaned.ends_with(
            "kept the branch fix\\u{9b}2J, \
             which has commits not merged into main\\u{202e}x\n"
        ),
        "{cleaned}"
    );
}

#[test]
fn a_queued_task_is_cancelled_and_a_running_one_is_refused() {
    let agent = FakeAgent::new()
        .write("ready", "")
        .step(Step::RunUntilStopped);
    let fixture = Fixture::new(&agent);
    let _stop = StopDaemon(&fixture.home);
    fixture.nook_ok(&["run", "a prompt"]);
    fixture.nook_ok(&["run", "a prompt"]);
    let ready = fixture.worktree(1).join("ready");
    wait_until(LONG, || {
        ready.exists().then_some(()).ok_or("no agent runs yet")
    });
    assert_eq!(fixture.state(2), TaskState::Queued);

    let stdout = fixture.nook_ok(&["task", "clean", "2"]);

    assert_eq!(stdout, "cancelled task 2, which had not started\n");
    assert_eq!(fixture.state(2), TaskState::Cleaned);

    let refused = fixture.nook(&["task", "clean", "1"]);

    assert_eq!(refused.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&refused.stderr);
    assert!(stderr.contains("task 1 is running"), "{stderr}");
    assert_eq!(fixture.state(1), TaskState::Running);
    assert!(ready.exists());
    assert_eq!(fixture.branches(), "nook/1");
}

#[test]
fn only_the_logs_of_cleaned_tasks_can_be_deleted() {
    let fixture = Fixture::new(&FakeAgent::new().write("added", "x\n"));
    let _stop = StopDaemon(&fixture.home);
    for _ in 1..=4 {
        fixture.nook_ok(&["run", "a prompt", "--wait"]);
    }
    for id in ["1", "2", "3"] {
        fixture.nook_ok(&["task", "clean", id]);
    }
    let nook = NookDir::new(fixture.home.nook_dir());
    let logged = || {
        let exists = |&id: &u64| {
            nook.task_logs(&project(), TaskId::new(id).unwrap())
                .exists()
        };
        (1..=4).filter(exists).collect::<Vec<_>>()
    };
    let events = || {
        let store = EventStore::open(&nook, &project()).expect("the store should open");
        [1, 2, 3, 4].map(|id| store.events(TaskId::new(id).unwrap()).unwrap())
    };
    // Nook tries to push task 4 after `--wait` has ended, and records why it cannot.
    wait_until(LONG, || {
        let store = EventStore::open(&nook, &project()).expect("the store should open");
        let task = store.task(TaskId::new(4).unwrap()).unwrap();
        task.push_failed.ok_or("no push yet")
    });
    let before = events();
    assert_eq!(logged(), [1, 2, 3, 4]);

    let refused = fixture.nook(&["task", "delete-logs", "4"]);
    assert_eq!(refused.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&refused.stderr);
    assert!(stderr.contains("task 4 is passed"), "{stderr}");
    assert_eq!(logged(), [1, 2, 3, 4]);

    let delete = |target| fixture.nook_ok(&["task", "delete-logs", target]);
    assert_eq!(delete("1"), "deleted the logs of task 1\n");
    assert_eq!(logged(), [2, 3, 4]);
    assert_eq!(delete("1"), "task 1 has no logs\n");

    let all = "deleted the logs of task 2\ndeleted the logs of task 3\n";
    assert_eq!(delete("--all"), all);
    assert_eq!(logged(), [4]);
    assert_eq!(delete("--all"), "no closed task has logs\n");

    // Neither a missing nor an ambiguous target deletes anything.
    for args in [
        &["task", "delete-logs"][..],
        &["task", "delete-logs", "4", "--all"],
    ] {
        assert_eq!(fixture.nook(args).status.code(), Some(2));
    }
    assert_eq!(logged(), [4]);
    assert_eq!(events(), before);
}
