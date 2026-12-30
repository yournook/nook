//! Tests of `nook task clean`, through the binary and the daemon.

mod common;

use common::project::{FAKE, Project};
use common::{LONG, project};
use nook_core::records::store::EventStore;
use nook_core::records::task::{TaskId, TaskState};
use nook_test_support::{FakeAgent, Step, TempHome, wait_until};

impl Project {
    /// With one slot and a gate that passes.
    fn new(agent: &FakeAgent) -> Self {
        let home = TempHome::new();
        let _ = agent.write_to(home.path());
        let gate = "[[gate]]\nname = \"test\"\ncommand = \"true\"\n";
        Self::create(home, &[], &format!("max_parallel = 1\n{FAKE}{gate}"))
    }

    /// The task branches that exist.
    fn branches(&self) -> String {
        self.repo
            .git(&["branch", "--list", "nook/*", "--format=%(refname:short)"])
    }
}

#[test]
fn a_passed_task_loses_its_worktree_and_its_merged_branch() {
    let fixture = Project::new(&FakeAgent::new().write("added", "x\n"));
    fixture.prints(&["run", "a prompt", "--wait"]);
    assert_eq!(fixture.task(1).state, TaskState::Passed);
    fixture.repo.git(&["merge", "--quiet", "nook/1"]);
    assert!(fixture.worktree(1).exists());

    let stdout = fixture.prints(&["task", "clean", "1"]);

    assert_eq!(
        stdout,
        format!(
            "cleaned task 1\nremoved the worktree {}\n\
             deleted the branch nook/1, which was merged\n",
            fixture.worktree(1).display()
        )
    );
    assert_eq!(fixture.task(1).state, TaskState::Cleaned);
    assert!(!fixture.worktree(1).exists());
    assert_eq!(fixture.branches(), "");
}

#[test]
fn a_branch_with_unmerged_commits_is_kept() {
    let fixture = Project::new(&FakeAgent::new().write("added", "x\n"));
    fixture.prints(&["run", "a prompt", "--wait"]);
    let base = fixture.repo.git(&["branch", "--show-current"]);

    let stdout = fixture.prints(&["task", "clean", "1"]);

    assert_eq!(
        stdout,
        format!(
            "cleaned task 1\nremoved the worktree {}\n\
             kept the branch nook/1, which has commits not merged into {base}\n",
            fixture.worktree(1).display()
        )
    );
    assert_eq!(fixture.task(1).state, TaskState::Cleaned);
    assert!(!fixture.worktree(1).exists());
    assert_eq!(fixture.repo.git(&["show", "nook/1:added"]), "x");
}

#[test]
fn the_name_of_a_branch_cannot_control_the_terminal() {
    let fixture = Project::new(&FakeAgent::new().write("added", "x\n"));
    fixture.repo.git(&["branch", "-m", "main\u{202e}x"]);
    fixture.repo.git(&[
        "symbolic-ref",
        "refs/remotes/origin/HEAD",
        "refs/remotes/origin/main\u{202e}x",
    ]);

    let started = fixture.prints(&["run", "a prompt", "--wait", "--branch", "fix\u{9b}2J"]);
    let cleaned = fixture.prints(&["task", "clean", "1"]);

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
    let fixture = Project::new(&agent);
    fixture.prints(&["run", "a prompt"]);
    fixture.prints(&["run", "a prompt"]);
    let ready = fixture.worktree(1).join("ready");
    wait_until(LONG, || {
        ready.exists().then_some(()).ok_or("no agent runs yet")
    });
    assert_eq!(fixture.task(2).state, TaskState::Queued);

    let stdout = fixture.prints(&["task", "clean", "2"]);

    assert_eq!(stdout, "cancelled task 2, which had not started\n");
    assert_eq!(fixture.task(2).state, TaskState::Cleaned);

    let stderr = fixture.refused(&["task", "clean", "1"]);
    assert!(stderr.contains("task 1 is running"), "{stderr}");
    assert_eq!(fixture.task(1).state, TaskState::Running);
    assert!(ready.exists());
    assert_eq!(fixture.branches(), "nook/1");
}

#[test]
fn only_the_logs_of_cleaned_tasks_can_be_deleted() {
    let fixture = Project::new(&FakeAgent::new().write("added", "x\n"));
    for _ in 1..=4 {
        fixture.prints(&["run", "a prompt", "--wait"]);
    }
    for id in ["1", "2", "3"] {
        fixture.prints(&["task", "clean", id]);
    }
    let nook = fixture.nook_dir();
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

    let stderr = fixture.refused(&["task", "delete-logs", "4"]);
    assert!(stderr.contains("task 4 is passed"), "{stderr}");
    assert_eq!(logged(), [1, 2, 3, 4]);

    let delete = |target| fixture.prints(&["task", "delete-logs", target]);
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
        fixture.nook(args, 2);
    }
    assert_eq!(logged(), [4]);
    assert_eq!(events(), before);
}
