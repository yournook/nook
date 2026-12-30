//! Tests of `nook task approve` and `nook task reject`, through the binary and
//! the daemon that it starts.

mod common;

use common::project::Project;
use nook_core::records::task::TaskState;
use nook_test_support::{FakeAgent, git};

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

impl Project {
    /// Its agent changes nothing, and its gate passes.
    fn new() -> Self {
        let gate = "[[gate]]\nname = \"test\"\ncommand = \"true\"\n";
        Self::with_agent(&FakeAgent::new(), gate)
    }

    /// Runs the first task, which needs review, and returns its commit.
    fn task_that_needs_review(&self) -> String {
        self.nook(&["run", "a prompt", "--wait"], 6);
        self.repo.head()
    }
}

#[test]
fn an_approval_records_the_reason_that_was_given() {
    let fixture = Project::new();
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
    let fixture = Project::new();
    fixture.task_that_needs_review();
    let before = fixture.every_event();

    // A missing reason is a wrong command line.
    fixture.nook(&["task", "reject", "1"], 2);
    fixture.nook(&["task", "reject", "1", "--reason", ""], 2);
    assert_eq!(fixture.every_event(), before);

    // A blank one is only found by the daemon.
    let message = fixture.refused(&["task", "reject", "1", "--reason", "  "]);
    assert!(message.contains("needs a reason"), "{message}");
    let message = fixture.refused(&["task", "approve", "1", "--reason", "  "]);
    assert!(message.contains("needs a reason"), "{message}");

    assert_eq!(fixture.every_event(), before);
    assert_eq!(fixture.details(1)["state"], "needs_review");
}

/// Protects `docs/security-model.md#what-nook-protects`, "The verdict belongs to the commit."
#[test]
fn a_commit_added_after_the_checks_stops_the_approval_but_not_the_rejection() {
    let fixture = Project::new();
    let checked = fixture.task_that_needs_review();
    let worktree = fixture.worktree(1);
    git(&worktree, &["commit", "--allow-empty", "-q", "-m", "after"]);
    let current = git(&worktree, &["rev-parse", "HEAD"]);
    assert_ne!(current, checked);
    let before = fixture.every_event();

    let message = fixture.refused(&["task", "approve", "1"]);

    assert!(message.contains(&checked), "{message}");
    assert!(message.contains(&current), "{message}");
    assert!(message.contains("not approved"), "{message}");
    assert_eq!(fixture.details(1)["state"], "needs_review");
    assert_eq!(fixture.every_event(), before);

    fixture.nook(&["task", "reject", "1", "--reason", "it moved"], 0);

    let details = fixture.details(1);
    assert_eq!(details["state"], "failed");
    // The decision is about the commit that was checked.
    assert_eq!(details["decision"]["commit"], checked);
}

#[test]
fn a_task_that_does_not_need_review_cannot_be_decided() {
    let fixture = Project::new();
    fixture.nook(&["daemon", "start"], 0);
    let ids: Vec<(u64, TaskState)> = NOT_IN_REVIEW
        .into_iter()
        .map(|state| (fixture.record_task(state, "recorded by the test"), state))
        .collect();
    let before = fixture.every_event();

    for (id, state) in ids {
        let id = id.to_string();
        for args in [
            ["task", "approve", &id, "--reason", "fine"],
            ["task", "reject", &id, "--reason", "no"],
        ] {
            let message = fixture.refused(&args);
            assert!(message.contains(&format!("is {state}")), "{message}");
        }
        assert_eq!(
            fixture.details(id.parse().unwrap())["state"],
            state.as_str()
        );
    }

    assert_eq!(fixture.every_event(), before);
}

#[test]
fn a_broken_nook_toml_does_not_stop_an_approval() {
    let fixture = Project::new();
    fixture.task_that_needs_review();
    fixture.repo.write_nook_toml("this is [not valid");
    fixture.repo.commit("break nook.toml");

    fixture.nook(&["task", "approve", "1"], 0);

    assert_eq!(fixture.details(1)["state"], "passed");
}
