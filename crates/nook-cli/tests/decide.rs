//! Tests of `nook task approve` and `nook task reject`, through the binary and
//! the daemon that it starts.

mod common;

use std::process::{Output, Stdio};

use common::{StopDaemon, is_about_the_branch, project};
use nook_core::event::{Event, TaskCreated};
use nook_core::paths::NookDir;
use nook_core::queue::Priority;
use nook_core::store::EventStore;
use nook_core::task::TaskState;
use nook_test_support::{FakeAgent, TempHome, TestRepo, git, stderr_of};
use serde_json::Value;

/// The states in which a task cannot be decided about.
const NOT_IN_REVIEW: [TaskState; 8] = [
    TaskState::Queued,
    TaskState::Preparing,
    TaskState::Running,
    TaskState::Verifying,
    TaskState::Passed,
    TaskState::Failed,
    TaskState::Error,
    TaskState::Cleaned,
];

/// The registered project `app` with an agent that changes nothing, so that
/// its task needs review.
struct Fixture {
    home: TempHome,
    repo: TestRepo,
}

impl Fixture {
    /// `nook.toml` is committed, with the agent and one gate, which passes.
    fn new() -> Self {
        let home = TempHome::new();
        let agent = FakeAgent::new().write_to(home.path());
        let repo = TestRepo::init(home.path().join("repo"));
        repo.set_user();
        repo.write_nook_toml(&format!(
            "[[agent]]\nname = \"fake\"\ncommand = \"{}\"\n\
             [[gate]]\nname = \"test\"\ncommand = \"true\"\n",
            agent.path().display()
        ));
        repo.commit("initial commit");
        home.register_project("app", repo.path());
        Self { home, repo }
    }

    /// Runs the first task, which needs review, and returns its commit.
    fn task_that_needs_review(&self) -> String {
        self.nook(&["run", "a prompt", "--wait"], 6);
        self.repo.head()
    }

    fn nook_output(&self, args: &[&str]) -> Output {
        self.home
            .command(env!("CARGO_BIN_EXE_nook"))
            .args(args)
            .current_dir(self.repo.path())
            .stdin(Stdio::null())
            .output()
            .expect("nook should run")
    }

    /// Runs `nook` with `args`, which must exit with `code`.
    #[track_caller]
    fn nook(&self, args: &[&str], code: i32) -> Output {
        let output = self.nook_output(args);
        assert_eq!(output.status.code(), Some(code), "{output:?}");
        output
    }

    /// Runs `nook` with `args`, which must fail with code 1, and returns what
    /// it printed to the standard error. Code 2 is for a command line that is
    /// not valid.
    #[track_caller]
    fn nook_fails(&self, args: &[&str]) -> String {
        let output = self.nook(args, 1);
        stderr_of(&output)
    }

    /// The `task` of `nook status <id> --json`.
    #[track_caller]
    fn details(&self, id: u64) -> Value {
        let output = self.nook(&["status", &id.to_string(), "--json"], 0);
        let mut json: Value = serde_json::from_slice(&output.stdout).expect("the output is JSON");
        json["task"].take()
    }

    #[track_caller]
    fn state(&self, id: u64) -> String {
        self.details(id)["state"]
            .as_str()
            .expect("the state is a string")
            .to_owned()
    }

    fn store(&self) -> EventStore {
        EventStore::create(&NookDir::new(self.home.nook_dir()), &project())
            .expect("the store should open")
    }

    /// Every event of every task.
    fn events(&self) -> Vec<Event> {
        let store = self.store();
        let tasks = store.tasks().expect("the tasks should be read");
        tasks
            .into_iter()
            .flat_map(|task| store.events(task.id).expect("the events should be read"))
            .map(|recorded| recorded.event)
            .filter(|event| !is_about_the_branch(event))
            .collect()
    }

    /// Records a task in `state` as the daemon would have. Call it while the
    /// daemon runs: one that starts ends the active tasks.
    fn record(&self, state: TaskState) -> u64 {
        let nook = NookDir::new(self.home.nook_dir());
        let created = |id| {
            let branch = format!("nook/{id}");
            TaskCreated {
                worktree: nook.worktrees(&project()).join(branch.replace('/', "-")),
                branch,
                state,
                reason: "recorded by the test".to_owned(),
                prompt: Some("a prompt".to_owned()),
                agent: Some("fake".to_owned()),
                scope: Vec::new(),
                interactive: false,
                issue: None,
                title: None,
                by_label: false,
                after: Vec::new(),
                blocked_by: Vec::new(),
                priority: Priority::Normal,
                from_file: None,
                reach: None,
                by_lead: None,
            }
        };
        let task = self.store().create_task(created);
        task.expect("the task should be created").id.get()
    }
}

#[test]
fn an_approval_records_the_reason_that_was_given() {
    let fixture = Fixture::new();
    let _stop = StopDaemon(&fixture.home);
    let commit = fixture.task_that_needs_review();
    let reason = "the empty change is intended";

    fixture.nook(&["task", "approve", "1", "--reason", reason], 0);

    let details = fixture.details(1);
    assert_eq!(details["state"], "passed");
    assert_eq!(details["reason"], reason);
    assert_eq!(
        details["decision"],
        serde_json::json!({
            "by": "user",
            "commit": commit,
            "verdict": "approved",
            "reason": reason,
        })
    );
}

#[test]
fn a_rejection_needs_a_reason_that_says_something() {
    let fixture = Fixture::new();
    let _stop = StopDaemon(&fixture.home);
    fixture.task_that_needs_review();
    let before = fixture.events();

    // A missing reason is a wrong command line.
    fixture.nook(&["task", "reject", "1"], 2);
    fixture.nook(&["task", "reject", "1", "--reason", ""], 2);
    assert_eq!(fixture.events(), before);

    // A blank one is only found by the daemon.
    let message = fixture.nook_fails(&["task", "reject", "1", "--reason", "  "]);
    assert!(message.contains("needs a reason"), "{message}");
    let message = fixture.nook_fails(&["task", "approve", "1", "--reason", "  "]);
    assert!(message.contains("needs a reason"), "{message}");

    assert_eq!(fixture.events(), before);
    assert_eq!(fixture.state(1), "needs_review");
}

/// Protects `docs/security-model.md#what-nook-protects`, "The verdict belongs to the commit."
#[test]
fn a_commit_added_after_the_checks_stops_the_approval_but_not_the_rejection() {
    let fixture = Fixture::new();
    let _stop = StopDaemon(&fixture.home);
    let checked = fixture.task_that_needs_review();
    let worktree = fixture.home.nook_dir().join("worktrees/app/nook-1");
    git(&worktree, &["commit", "--allow-empty", "-q", "-m", "after"]);
    let current = git(&worktree, &["rev-parse", "HEAD"]);
    assert_ne!(current, checked);
    let before = fixture.events();

    let message = fixture.nook_fails(&["task", "approve", "1"]);

    assert!(message.contains(&checked), "{message}");
    assert!(message.contains(&current), "{message}");
    assert!(message.contains("not approved"), "{message}");
    assert_eq!(fixture.state(1), "needs_review");
    assert_eq!(fixture.events(), before);

    fixture.nook(&["task", "reject", "1", "--reason", "it moved"], 0);

    let details = fixture.details(1);
    assert_eq!(details["state"], "failed");
    // The decision is about the commit that was checked.
    assert_eq!(details["decision"]["commit"], checked);
}

#[test]
fn a_task_that_does_not_need_review_cannot_be_decided() {
    let fixture = Fixture::new();
    let _stop = StopDaemon(&fixture.home);
    fixture.nook(&["daemon", "start"], 0);
    let ids: Vec<(u64, TaskState)> = NOT_IN_REVIEW
        .into_iter()
        .map(|state| (fixture.record(state), state))
        .collect();
    let before = fixture.events();

    for (id, state) in ids {
        let id = id.to_string();
        for args in [
            ["task", "approve", &id, "--reason", "fine"],
            ["task", "reject", &id, "--reason", "no"],
        ] {
            let message = fixture.nook_fails(&args);
            assert!(message.contains(&format!("is {state}")), "{message}");
        }
        assert_eq!(fixture.state(id.parse().unwrap()), state.as_str());
    }

    assert_eq!(fixture.events(), before);
}

#[test]
fn a_broken_nook_toml_does_not_stop_an_approval() {
    let fixture = Fixture::new();
    let _stop = StopDaemon(&fixture.home);
    fixture.task_that_needs_review();
    fixture.repo.write_nook_toml("this is [not valid");
    fixture.repo.commit("break nook.toml");

    fixture.nook(&["task", "approve", "1"], 0);

    assert_eq!(fixture.state(1), "passed");
}
