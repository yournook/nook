//! What the pictures of the design show.

use nook_core::config::OnFail;
use nook_core::event::{SignalKind, Subject};
use nook_core::subscription::TaskOverview;
use nook_core::task::TaskState;

use super::*;
use crate::reader::{Results, Source};

/// Tasks like those in the pictures of `docs/terminal-ui-design.md`, so that the
/// two can be compared, and the results of task 18 among them.
pub(crate) fn like_the_design() -> (Vec<TaskOverview>, Results) {
    let tasks = tasks_like_the_design();
    let chosen = tasks.iter().find(|task| task.task.id.get() == 18);
    let results = results_like_the_design(chosen.unwrap());
    (tasks, results)
}

fn closed_like_the_design() -> Vec<TaskOverview> {
    let closed = [
        (
            7,
            TaskState::Cleaned,
            "Add a health check for the worker",
            "removed the worktree and deleted the merged branch",
            3,
        ),
        (
            8,
            TaskState::Dropped,
            "Cache the rendered Markdown",
            "measured it, not worth the extra state",
            2,
        ),
        (
            9,
            TaskState::Dropped,
            "Try another HTML sanitizer",
            "superseded by task 18",
            1,
        ),
    ];
    closed
        .into_iter()
        .map(|(id, state, prompt, reason, days)| TaskOverview {
            prompt: Some(prompt.to_owned()),
            previous_state: Some(TaskState::Passed),
            ..task(id, state, reason, days * 86400)
        })
        .collect()
}

#[expect(clippy::too_many_lines, reason = "it is a list of tasks")]
fn tasks_like_the_design() -> Vec<TaskOverview> {
    use TaskState::{Error, Failed, NeedsReview, Passed, Preparing, Queued, Running};
    let (spec, risk, lint) = (
        "every check passed, but Specs are approved by humans",
        "every check passed, but high risk: deletes data",
        "every check passed, but lint: passed before, exit code 1 now",
    );
    let login = "Add rate limiting to the login endpoint\n\n\
                 An attacker can try passwords as fast as the server answers.";
    let api = "Regenerate the API client from the schema";
    let config = "Fix the crash when the config file is empty";
    // With the minutes since the state began.
    let rows = [
        (
            10,
            Passed,
            "Remove the unused feature flags",
            "every check passed",
            1440,
        ),
        (
            11,
            Passed,
            "Use the new logger in the mailer",
            "every check passed",
            300,
        ),
        (
            12,
            NeedsReview,
            "Delete accounts never confirmed",
            risk,
            120,
        ),
        (14, NeedsReview, config, "the task changed nothing", 60),
        (
            15,
            Error,
            "Move image uploads to a background job",
            "agent: exit code 1",
            60,
        ),
        (16, NeedsReview, api, lint, 50),
        (
            17,
            Failed,
            "Export the customer list as CSV",
            "test: exit code 101",
            25,
        ),
        (18, NeedsReview, login, spec, 12),
        (
            20,
            Running,
            "Sort the search results by newest first",
            "setup finished",
            8,
        ),
        (
            21,
            Running,
            "Rework the settings page",
            "setup finished",
            21,
        ),
        (
            22,
            Preparing,
            "Show unread messages in the sidebar",
            "a slot became free",
            0,
        ),
        (
            23,
            Queued,
            "Update the changelog for 0.4.0",
            "waits for a slot",
            1,
        ),
    ];
    let mut tasks: Vec<TaskOverview> = rows
        .into_iter()
        .map(|(id, state, prompt, reason, minutes)| TaskOverview {
            prompt: Some(prompt.to_owned()),
            issue: [(12, 47), (14, 55), (17, 49), (18, 52)]
                .iter()
                .find_map(|&(task, number)| (task == id).then(|| issue(number))),
            previous_state: match state {
                Error => Some(Running),
                NeedsReview | Failed | Passed => Some(TaskState::Verifying),
                _ => None,
            },
            // The gate `mutation` of task 18 did not pass, nor did `lint` of task 16.
            checks_passed: Some(!matches!(id, 16..=18)),
            ..task(id, state, reason, minutes * 60)
        })
        .collect();
    tasks.extend(closed_like_the_design());
    tasks.push(TaskOverview {
        prompt: Some("Replace the hand-written date parser".to_owned()),
        ..verifying(19, (2, 4, "lint"), 60)
    });
    tasks.sort_by_key(|overview| overview.task.id);
    tasks
}

fn results_like_the_design(chosen: &TaskOverview) -> Results {
    let results = changed(
        results(chosen),
        &[
            "Limit the login attempts per email address",
            "Update the spec to 10 attempts a minute",
            "Remove the old login form",
        ],
        &[
            ("docs/spec/auth.md", Some((2, 2))),
            ("src/auth/limit.rs", Some((84, 0))),
            ("src/auth/login.rs", Some((12, 5))),
            ("Cargo.lock", Some((9, 0))),
            ("tests/login.rs", Some((31, 8))),
            ("tests/legacy_login.rs", Some((0, 46))),
        ],
    );
    let results = checked(results, "format", 0, OnFail::Fail);
    let results = checked(results, "lint", 0, OnFail::Fail);
    let results = checked(results, "test", 0, OnFail::Fail);
    let mut results = checked(results, "mutation", 2, OnFail::Review);
    let check = |name: &str| {
        Some(Subject::Check {
            name: name.to_owned(),
        })
    };
    let spec = Subject::File {
        path: "docs/spec/auth.md".to_owned(),
        line: Some(20),
    };
    results.details.signals = vec![
        signal(
            SignalKind::ProtectedFileChanged,
            Some(spec),
            "Specs are approved by humans",
        ),
        signal(
            SignalKind::ProtectedFileChanged,
            Some(file("tests/legacy_login.rs")),
            "Tests are not deleted",
        ),
        signal(
            SignalKind::HighRisk,
            Some(file("Cargo.lock")),
            "A dependency changed",
        ),
        signal(
            SignalKind::GateNotPassed,
            check("mutation"),
            "mutation: exit code 2",
        ),
        signal(
            SignalKind::ResultChanged,
            check("test"),
            "test: exit code 101 before, passed now",
        ),
    ];
    results
}

/// The texts of the results of [`like_the_design`].
pub(crate) fn text_like_the_design(source: &Source) -> [String; 2] {
    let text = match source {
        Source::File { .. } => {
            "file docs/spec/auth.md\n\
             @@ -18,9 +18,9 @@ ## Login\n \
             A login needs an email address and a password.\n \n\
             -After 5 failed attempts the account is locked for 15 minutes, and an email is sent.\n\
             +After 10 failed attempts in a minute, further attempts are refused for a minute.\n \n \
             The answer never says whether the email address exists.\n \n\
             -Example: the sixth attempt with a correct password is refused.\n\
             +Example: the eleventh attempt within a minute is refused.\n"
        }
        Source::Log { .. } => {
            "running 3 tests\n\
             test login_is_limited ... ok\n\
             test export_has_a_header ... FAILED\n\
             test login_works ... ok\n\n\
             error: test failed, to rerun pass `--lib`\n"
        }
        Source::Commit { .. } => return named(source),
    };
    [text.to_owned(), String::new()]
}
