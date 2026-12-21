//! What asks for a decision of the user.

use nook_core::config::{OnFail, RiskLevel};
use nook_core::event::{MatchedRiskRule, Risk, Signal, SignalKind, Subject};
use nook_core::subscription::TaskOverview;
use nook_core::task::TaskState;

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

/// A task that needs a decision for four reasons, with its results.
pub(crate) fn several_signals() -> (TaskOverview, Results) {
    let overview = TaskOverview {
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
            "The tests are protected",
        ),
        signal(SignalKind::HighRisk, Some(file(login)), "Signing in"),
        signal(SignalKind::GateNotPassed, Some(check), "lint: exit code 1"),
        signal(SignalKind::NoGate, None, "The task has no gate"),
    ];
    (overview, results)
}
