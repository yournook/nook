//! Pull requests, and what GitHub says about them.

use std::path::PathBuf;
use std::time::Duration;

use nook_protocol::config::OnFail;
use nook_protocol::event::{Event as Recorded, PullRequest, RecordedEvent};
use nook_protocol::protocol::Response;
use nook_protocol::pull_request::{
    Comment, Conflict, MergeMethod, MergePlan, MergeQueue, MergeTarget, Mergeability, Plan,
    PullRequestCheck, PullRequestCheckOutcome, PullRequestState, PullRequestStatus,
    PullRequestUnreachable, Review, ReviewVerdict, Rules, Target,
};
use nook_protocol::task::{Task, TaskId, TaskState};

use super::*;
use crate::app::{App, Update};
use crate::fixtures::answers::Asked;
use crate::reader::Results;
use crate::theme::Scheme;

use ratatui::crossterm::event::{Event, KeyCode};

/// The pull request 40 of task `id`, which has the commit of [`task`].
pub(crate) fn pull_request(id: u64) -> PullRequest {
    PullRequest {
        number: 40,
        url: "https://github.com/yournook/app/pull/40".to_owned(),
        title: format!("Task number {id}"),
        commit: "c0de".to_owned(),
    }
}

/// What GitHub says of pull request 40 when nothing is wrong with it: open, on the
/// commit of [`task`], into `main`, and no check, review, or comment yet.
pub(crate) fn github() -> PullRequestStatus {
    PullRequestStatus {
        state: PullRequestState::Open,
        commit: "c0de".to_owned(),
        base: "main".into(),
        base_commit: Some("ba5e".to_owned()),
        mergeability: Mergeability::Clean,
        checks: Vec::new(),
        reviews: Vec::new(),
        comments: Vec::new(),
        has_more: false,
        is_draft: false,
        rules: Rules::Met,
        checks_registered: true,
        merge_queue: MergeQueue::NoQueue,
    }
}

/// What GitHub says of pull request 40 after somebody else pushed a commit to it, whose
/// check passed and which was approved.
pub(crate) fn other_commits() -> PullRequestStatus {
    let theirs = PullRequestStatus {
        commit: "f00d".to_owned(),
        ..github()
    };
    let passed = with_check(theirs, "test", PullRequestCheckOutcome::Passed);
    with_review(passed, "mika", ReviewVerdict::Approved, false)
}

/// What GitHub says of pull request 40 after it threw that out of the merge queue.
pub(crate) fn taken_out() -> PullRequestStatus {
    PullRequestStatus {
        merge_queue: MergeQueue::TakenOut {
            id: "1".to_owned(),
            commit: "c0de".to_owned(),
            reason: Some("failed checks".to_owned()),
        },
        ..with_check(github(), "test", PullRequestCheckOutcome::Passed)
    }
}

/// `status` with a check of this `outcome`.
pub(crate) fn with_check(
    mut status: PullRequestStatus,
    name: &str,
    outcome: PullRequestCheckOutcome,
) -> PullRequestStatus {
    status.checks.push(PullRequestCheck {
        name: name.to_owned(),
        outcome,
        url: None,
        job: None,
        log: None,
    });
    status
}

/// `status` with the log of the check `name`.
pub(crate) fn with_log(mut status: PullRequestStatus, name: &str) -> PullRequestStatus {
    for check in status.checks.iter_mut().filter(|check| check.name == name) {
        check.log = Some(PathBuf::from(format!("/logs/pull-request/{name}.log")));
    }
    status
}

/// `status` with the review of `author`.
pub(crate) fn with_review(
    mut status: PullRequestStatus,
    author: &str,
    verdict: ReviewVerdict,
    is_answered: bool,
) -> PullRequestStatus {
    status.reviews.push(Review {
        id: format!("review-{}", status.reviews.len() + 1),
        author: author.to_owned(),
        verdict,
        is_answered,
    });
    status
}

/// `status` with a comment of `author`, on the line of a file if `place` is given.
pub(crate) fn with_comment(
    mut status: PullRequestStatus,
    author: &str,
    place: Option<(&str, u64)>,
    body: &str,
) -> PullRequestStatus {
    status.comments.push(Comment {
        author: author.to_owned(),
        path: place.map(|(path, _)| path.to_owned()),
        line: place.map(|(_, line)| line),
        body: body.to_owned(),
        by_member: true,
    });
    status
}

/// `status` of a pull request that conflicts with its base, in these files if they
/// are known.
pub(crate) fn conflicting(
    mut status: PullRequestStatus,
    files: Option<&[&str]>,
) -> PullRequestStatus {
    status.mergeability = Mergeability::Conflict(Conflict {
        base_commit: "ba5e".to_owned(),
        files: files.map(|files| files.iter().map(|file| (*file).to_owned()).collect()),
    });
    status
}

/// `status` of a pull request in `state`.
pub(crate) fn in_state(
    mut status: PullRequestStatus,
    state: PullRequestState,
) -> PullRequestStatus {
    status.state = state;
    status
}

/// A Passed task with pull request 40, about which GitHub said `status` last.
pub(crate) fn with_status(id: u64, status: PullRequestStatus, seconds: u64) -> Task {
    Task {
        previous_state: Some(TaskState::Verifying),
        pull_request: Some(pull_request(id)),
        pull_request_status: Some(status),
        ..task(id, TaskState::Passed, "every check passed", seconds)
    }
}

/// Tells the app that GitHub said `status` of the pull request of task `id`, as an
/// event of the subscription does.
pub(crate) fn observe(app: &mut App, id: u64, status: PullRequestStatus) {
    let event = Recorded::PullRequestObserved(Box::new(status));
    happened(app, id, event);
}

/// Tells the app that GitHub has not answered for `seconds`, the last time at `now`.
pub(crate) fn lose_github(app: &mut App, id: u64, seconds: u64) {
    let last_answer = now() - Duration::from_secs(seconds);
    let detail = "gh: could not resolve host".to_owned();
    let event = Recorded::PullRequestUnreachable(PullRequestUnreachable {
        last_answer,
        detail,
    });
    happened(app, id, event);
}

/// Tells the app that `event` was recorded for task `id`.
pub(crate) fn happened(app: &mut App, id: u64, event: Recorded) {
    let recorded = RecordedEvent {
        seq: 100,
        task: TaskId::new(id).unwrap(),
        recorded_at: now(),
        event,
    };
    from_daemon(app, Update::Message(Response::Event(Box::new(recorded))));
}

/// `overview` after GitHub has not answered for `seconds`, the last time at `now`.
pub(crate) fn unreachable_for(mut overview: Task, seconds: u64) -> Task {
    overview.pull_request_unreachable = Some(PullRequestUnreachable {
        last_answer: now() - Duration::from_secs(seconds),
        detail: "gh: could not resolve host".to_owned(),
    });
    overview
}

/// What the daemon would do for the pull request of task `id`, into the open one
/// with the number `open` if there is one.
pub(crate) fn plan(id: u64, open: Option<u64>) -> Box<Plan> {
    Box::new(Plan {
        target: Target {
            repository: "yournook/app".to_owned(),
            base: "main".to_owned(),
            commit: "c0de".to_owned(),
            pull_request: open,
            early: None,
        },
        branch: format!("nook/{id}"),
        commits: 2,
        from_base: 0,
        title: "Use the new logger in the mailer".to_owned(),
        body: "Use the new logger in the mailer.\n\nKeep the messages as they are.\n\n\
               Checked by Nook:\n\n\
               - gates: ✓ format ✓ lint ✓ test ✓ mutation\n\
               - approved: nothing needed a person\n"
            .to_owned(),
    })
}

/// What a merge of pull request 40 would be, with every method.
pub(crate) fn merge_plan() -> Box<MergePlan> {
    Box::new(MergePlan {
        target: MergeTarget {
            repository: "yournook/app".to_owned(),
            number: 40,
            base: "main".to_owned(),
            commit: "c0de".to_owned(),
            into_queue: false,
        },
        title: "Use the new logger in the mailer".to_owned(),
        checks: 3,
        reviews: with_review(github(), "mika", ReviewVerdict::Approved, false).reviews,
        methods: vec![MergeMethod::Squash, MergeMethod::Merge, MergeMethod::Rebase],
    })
}

/// The dialog for the pull request of a task that was retried with another prompt.
pub(crate) fn pull_request_of_a_retry(scheme: Scheme, size: (u16, u16)) -> App {
    let (tasks, _) = like_the_design();
    let mut app = app(scheme, tasks);
    app.spaces.shown_mut().select(TaskId::new(11).unwrap());
    app.settle_details();
    render(&mut app, size.0, size.1);
    app.event(Event::Key(KeyCode::Char('p').into()));
    let Some((form, Asked::PullRequest(_, task))) = app.asks.pop().map(answers::asked) else {
        panic!("the daemon was not asked");
    };
    let mut plan = plan(task.get(), None);
    plan.body = "Checked by Nook:\n\n\
                 - gates: ✓ format ✓ lint ✓ test ✓ mutation\n\
                 - approved: nothing needed a person\n\
                 - runs: 2\n\n\
                 <details>\n<summary>Prompt of run 2</summary>\n\n\
                 > Log the address of the receiver too\n\n\
                 </details>\n\n\
                 <details>\n<summary>Prompt of run 1</summary>\n\n\
                 > Use the new logger in the mailer\n\n\
                 </details>\n"
        .to_owned();
    app.answered(answers::plan(form, Ok(plan)));
    app
}

/// What GitHub says when mika asks for changes, with the comments of the picture
/// `pull-request-details` of the design. The checks passed.
pub(crate) fn mika_asks_for_changes() -> PullRequestStatus {
    use PullRequestCheckOutcome::Passed;
    let status = with_check(with_check(github(), "build", Passed), "test", Passed);
    let status = with_review(status, "mika", ReviewVerdict::ChangesRequested, false);
    let status = with_comment(status, "mika", None, "Two things before this can go in.");
    let export = Some(("src/export.ts", 73));
    let text = "trim() also removes spaces that belong to the name.";
    let status = with_comment(status, "mika", export, text);
    let help = Some(("src/main.ts", 15));
    with_comment(status, "mika", help, "Please add a line to the help text.")
}

/// What GitHub says when a check failed and its log was fetched, and another runs.
pub(crate) fn test_fails_on_github() -> PullRequestStatus {
    use PullRequestCheckOutcome::{Failed, Passed, Running};
    let status = with_check(with_check(github(), "build", Passed), "test", Failed);
    with_log(with_check(status, "lint", Running), "test")
}

/// What GitHub says when `main` changed the files of the task, and the checks passed.
fn main_moved_on() -> PullRequestStatus {
    use PullRequestCheckOutcome::Passed;
    let status = with_check(with_check(github(), "build", Passed), "test", Passed);
    conflicting(status, Some(&["src/export.ts", "src/main.ts"]))
}

/// What GitHub says when a check failed and `main` changed a file of the task.
pub(crate) fn failed_and_in_conflict() -> PullRequestStatus {
    conflicting(test_fails_on_github(), Some(&["src/export.ts"]))
}

/// Gives `overview`, which passed, the pull request 40 of the pictures with `status`.
fn with_github(overview: &mut Task, status: PullRequestStatus) {
    let title = title_of(overview);
    overview.state = TaskState::Passed;
    overview.reason = "every check passed".to_owned();
    overview.pull_request = Some(PullRequest {
        title,
        ..pull_request(overview.id.get())
    });
    overview.pull_request_status = Some(status);
}

fn title_of(overview: &Task) -> String {
    let prompt = overview.prompt.as_deref().unwrap_or_default();
    prompt.lines().next().unwrap_or_default().to_owned()
}

/// The tasks of [`like_the_design`], and the results of task 12, which passed, and
/// whose pull request has the `status` of GitHub, as in the picture
/// `pull-request-details`.
fn like_the_design_with_a_review(status: PullRequestStatus) -> (Vec<Task>, Results) {
    let (mut tasks, _) = like_the_design();
    let chosen = by_id(&mut tasks, 12);
    with_github(chosen, status);
    let files = [
        ("src/export.ts", Some((4, 1))),
        ("src/main.ts", Some((1, 0))),
    ];
    let results = changed(
        results(chosen),
        &["Delete accounts never confirmed"],
        &files,
    );
    let results = checked(results, "test", 0, OnFail::Fail);
    let results = checked(results, "mutation", 0, OnFail::Review);
    (tasks, results)
}

/// The details of task 12 of [`like_the_design_with_a_review`], open over its board.
pub(crate) fn review_details(scheme: Scheme, size: (u16, u16), status: PullRequestStatus) -> App {
    let (tasks, results) = like_the_design_with_a_review(status);
    let mut app = app(scheme, tasks);
    app.spaces.shown_mut().select(results.details.task.id);
    app.settle_details();
    render(&mut app, size.0, size.1);
    open(&mut app, results, &text_like_the_design);
    app
}

/// The screens of [`review_details`], by the name of the picture: what GitHub says, and
/// what would be fixed.
pub(crate) fn pull_request_screens(scheme: Scheme, size: (u16, u16)) -> Vec<(&'static str, App)> {
    let details = |status| review_details(scheme, size, status);
    let after = |mut app: App, keys| {
        press_keys(&mut app, keys);
        app
    };
    let fix = || after(details(failed_and_in_conflict()), "f");
    let closed = in_state(github(), PullRequestState::Closed);
    vec![
        ("fix-pull-request", fix()),
        ("fix-edit", after(fix(), "e")),
        ("fix-closed", after(details(closed), "f")),
        (
            "details-pull-request-other-commits",
            details(other_commits()),
        ),
        (
            "details-pull-request-changes",
            details(mika_asks_for_changes()),
        ),
        (
            "details-pull-request-failed",
            details(test_fails_on_github()),
        ),
        ("details-pull-request-conflict", details(main_moved_on())),
        ("details-pull-request-taken-out", details(taken_out())),
    ]
}

/// Tasks whose pull requests need nothing of the user, one for each way that GitHub can
/// be about them, and one that works again and has the pull request of an earlier run.
pub(crate) fn ready_pull_requests() -> Vec<Task> {
    use PullRequestCheckOutcome::{Passed, Running};
    let ready = |id, prompt: &str, number, status| Task {
        prompt: Some(prompt.to_owned()),
        pull_request: Some(PullRequest {
            number,
            ..pull_request(id)
        }),
        ..with_status(id, status, 20 * 60)
    };
    let passed = || with_check(github(), "test", Passed);
    let pushed = PullRequestStatus {
        checks_registered: false,
        mergeability: Mergeability::Unknown,
        rules: Rules::Unknown,
        ..github()
    };
    let draft = PullRequestStatus {
        is_draft: true,
        ..passed()
    };
    let approval = PullRequestStatus {
        rules: Rules::NeedsApproval,
        ..passed()
    };
    let again = Task {
        prompt: Some("Rework the settings page".to_owned()),
        commit: None,
        pull_request: Some(PullRequest {
            number: 209,
            ..pull_request(36)
        }),
        pull_request_status: Some(passed()),
        runs: 2,
        ..task(36, TaskState::Running, "", 3 * 60)
    };
    vec![
        ready(30, "Show the plan on the invoice", 211, passed()),
        ready(31, "Add a dark mode", 212, github()),
        ready(
            32,
            "Sort the search results",
            213,
            with_check(passed(), "lint", Running),
        ),
        ready(33, "Update the changelog", 214, pushed),
        ready(34, "Remove the unused flags", 215, draft),
        ready(35, "Add rate limiting", 216, approval),
        ready(37, "Export the audit log", 217, other_commits()),
        again,
    ]
}

/// The tasks of [`like_the_design`], where some have a pull request that needs the
/// user and one that does not, and another was merged.
pub(crate) fn like_the_design_with_pull_requests() -> Vec<Task> {
    use PullRequestCheckOutcome::{Passed, Running};
    let (mut tasks, _) = like_the_design();
    let new = |id, prompt: &str, state| Task {
        prompt: Some(prompt.to_owned()),
        previous_state: Some(TaskState::Verifying),
        ..task(id, state, "every check passed", 40 * 60)
    };
    let mut failed = new(24, "Show the plan on the invoice", TaskState::Passed);
    with_github(&mut failed, test_fails_on_github());
    let merged = Task {
        previous_state: Some(TaskState::Passed),
        pull_request: Some(PullRequest {
            number: 38,
            ..pull_request(25)
        }),
        ..task(25, TaskState::Merged, "PR #38", 2 * 86400)
    };
    let runs = with_check(with_check(github(), "build", Passed), "lint", Running);
    with_github(by_id(&mut tasks, 10), runs);
    with_github(by_id(&mut tasks, 11), main_moved_on());
    with_github(by_id(&mut tasks, 12), mika_asks_for_changes());
    tasks.extend([
        failed,
        Task {
            prompt: Some("Add a dark mode".to_owned()),
            ..merged
        },
    ]);
    tasks.sort_by_key(|overview| overview.id);
    tasks
}
