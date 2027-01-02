use nook_protocol::config::{OnFail, RiskLevel};
use nook_protocol::event::{
    MatchedRiskRule, MovedTest, Place, RefChange, Risk, Signal, SignalKind, Subject,
};
use nook_protocol::judgment::NOTHING_CHECKED;
use nook_protocol::task::{Task, TaskState};

use super::*;
use crate::reader::Results;

pub(crate) fn signal(kind: SignalKind, subject: Option<Subject>, detail: &str) -> Signal {
    Signal {
        kind,
        subject,
        detail: detail.to_owned(),
    }
}

pub(crate) fn file(path: &str) -> Subject {
    Subject::File {
        path: path.to_owned(),
        line: None,
    }
}

pub(crate) fn moved_tests() -> Signal {
    let place = |path: &str, line| Place {
        path: path.to_owned(),
        line,
    };
    let test = |name: &str, line, to: &str| MovedTest {
        name: name.to_owned(),
        from: place("src/store.rs", line),
        to: place(to, 8),
    };
    let tests = vec![
        test("adds", 12, "src/add.rs"),
        test("reads", 20, "src/read.rs"),
    ];
    signal(
        SignalKind::TestWeakened,
        Some(Subject::MovedTests { tests }),
        "2 tests moved to 2 other files with the same code",
    )
}

/// The branches changed while the task ran.
pub(crate) fn changed_refs() -> Signal {
    let change = |name: &str, old: Option<&str>, new: Option<&str>| RefChange {
        name: name.to_owned(),
        old: old.map(str::to_owned),
        new: new.map(str::to_owned),
    };
    let refs = vec![
        change("refs/heads/a", None, Some("c0ffee")),
        change("refs/heads/b", Some("ba5e"), None),
    ];
    signal(
        SignalKind::RefChanged,
        Some(Subject::Refs { refs }),
        "2 branches or tags changed while the task ran, probably by the agent",
    )
}

pub(crate) fn with_a_focused_test() -> (Task, Results) {
    let detail = "only focused tests run, because \"Cart::sums the prices\" at \
                  cart/cart_test.go:33 is focused";
    let overview = task(18, TaskState::NeedsReview, detail, 12 * 60);
    let files = [("cart/cart_test.go", Some((1, 1)))];
    let results = changed(results(&overview), &["Fix the sum"], &files);
    let mut results = checked(results, "test", 0, OnFail::Fail);
    let subject = Subject::File {
        path: "cart/cart_test.go".to_owned(),
        line: Some(33),
    };
    results.details.signals = vec![signal(SignalKind::TestFocused, Some(subject), detail)];
    (overview, results)
}

pub(crate) fn several_signals() -> (Task, Results) {
    let overview = Task {
        previous_state: Some(TaskState::Verifying),
        checks_passed: Some(false),
        ..task(
            18,
            TaskState::NeedsReview,
            "protected file changed: the tests are protected",
            12 * 60,
        )
    };
    let login = "crates/server/src/authentication/session/login.rs";
    let results = changed(
        results(&overview),
        &["Add the rate limit\n\nFive tries a minute.", "Fix the test"],
        &[
            (login, Some((41, 3))),
            ("assets/logo.png", None),
            ("tests/login.rs", Some((1, 20))),
        ],
    );
    let results = checked(results, "test", 0, OnFail::Fail);
    let mut results = checked(results, "lint", 1, OnFail::Review);
    results.details.risk = Some(Risk {
        level: RiskLevel::High,
        rules: vec![
            MatchedRiskRule {
                level: RiskLevel::High,
                reason: "Signing in".to_owned(),
                files: vec![login.to_owned()],
            },
            MatchedRiskRule {
                level: RiskLevel::Medium,
                reason: "Pictures are seen by users".to_owned(),
                files: vec!["assets/logo.png".to_owned()],
            },
        ],
    });
    let check = Subject::Check {
        name: "lint".to_owned(),
    };
    results.details.signals = vec![
        signal(
            SignalKind::ProtectedFileChanged,
            Some(file("tests/login.rs")),
            "the protected file tests/login.rs changed (The tests are protected)",
        ),
        signal(
            SignalKind::HighRisk,
            Some(file(login)),
            &format!("the risk is high because {login} changed (Signing in)"),
        ),
        signal(
            SignalKind::GateNotPassed,
            Some(check),
            "the gate \"lint\" exited with code 1",
        ),
        signal(SignalKind::NoGate, None, NOTHING_CHECKED),
    ];
    (overview, results)
}
