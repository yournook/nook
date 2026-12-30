//! Every dialog in every way it can be: with and without what it asked for, refused,
//! and with a text of the user.

use nook_protocol::issue::OpenIssues;
use nook_protocol::pull_request::ReviewVerdict;
use nook_protocol::task::TaskId;

use super::*;
use crate::app::App;
use crate::theme::Scheme;

/// The size of a screen, and the app on it.
type Size = (u16, u16);
type Make = Box<dyn Fn(Size) -> App>;

/// Why the daemon refused, with what to do at the end.
pub(crate) const REFUSED: &str = "the task was changed by another client while this dialog was open, so nothing \
     was done; close it with esc, look at the task again in its details, and then \
     decide whether you still want to do this, because the answer may be another one";

/// Why there is no plan, with what to do at the end.
const NO_PLAN: &str = "the branch nook/11 cannot be pushed, because the repository has no remote that \
     git may push to; add one with `git remote add origin <url>`, or choose one with \
     `git config remote.pushDefault <name>`, log in with `gh auth login` if it is on \
     GitHub, and then open this dialog again";

/// The board with task `id` chosen.
fn chosen(id: u64) -> impl Fn(Size) -> App + Copy {
    move |size| {
        let (tasks, _) = like_the_design();
        let mut app = app(Scheme::Dark, tasks);
        render(&mut app, size.0, size.1);
        app.spaces.shown_mut().select(TaskId::new(id).unwrap());
        app.settle_details();
        app
    }
}

/// The details of a task that waits for a review.
fn review(size: Size) -> App {
    let mut app = chosen(12)(size);
    let (_, results) = like_the_design();
    app.spaces.shown_mut().select(results.details.task.id);
    app.settle_details();
    open(&mut app, results, &named);
    app
}

/// The details of a task with a gate that did not finish.
fn failed(size: Size) -> App {
    let (overview, results) = did_not_finish();
    let mut app = app(Scheme::Dark, vec![overview]);
    render(&mut app, size.0, size.1);
    app.spaces.shown_mut().select(results.details.task.id);
    open(&mut app, results, &named);
    app
}

/// The details of a task whose pull request can be merged.
fn ready(size: Size) -> App {
    let status = with_review(github(), "mika", ReviewVerdict::Approved, false);
    review_details(Scheme::Dark, size, status)
}

/// The details of a task that has a note.
fn noted(size: Size) -> App {
    let (overview, results) = with_a_note();
    let mut app = app(Scheme::Dark, vec![overview]);
    render(&mut app, size.0, size.1);
    app.spaces.shown_mut().select(results.details.task.id);
    open(&mut app, results, &named);
    app
}

/// The projects, with the keys in their list.
fn projects(size: Size) -> App {
    let mut app = managing(Scheme::Dark);
    render(&mut app, size.0, size.1);
    press_keys(&mut app, "\u{10}");
    app
}

/// The dialog after each of the `steps`, each of which is drawn before the next.
fn after(make: impl Fn(Size) -> App + 'static, steps: &'static [&'static str]) -> Make {
    Box::new(move |size| {
        let mut app = make(size);
        app.asks.clear();
        for keys in steps {
            press_keys(&mut app, keys);
            // What was not shown cannot be confirmed.
            render(&mut app, size.0, size.1);
        }
        app
    })
}

/// The dialog that `key` opens, before what it asked for is there.
fn asking(make: impl Fn(Size) -> App + 'static, key: &'static str) -> Make {
    Box::new(move |size| {
        let mut app = make(size);
        app.asks.clear();
        type_keys(&mut app, key);
        app
    })
}

/// The same when it cannot be had.
fn without(make: impl Fn(Size) -> App + 'static, key: &'static str) -> Make {
    let open = asking(make, key);
    Box::new(move |size| {
        let mut app = open(size);
        answers::refuse_last(&mut app, NO_PLAN);
        app
    })
}

/// The dialog of a resume after `keys`, of a task whose conversation is gone.
fn gone(make: impl Fn(Size) -> App + 'static, keys: &'static str) -> Make {
    let open = asking(make, keys);
    Box::new(move |size| {
        let mut app = open(size);
        give_resume(&mut app, Some(GONE));
        app
    })
}

/// The dialog of `make` after the daemon refused what it was asked for.
fn refused(make: Make) -> Make {
    Box::new(move |size| {
        let mut app = make(size);
        type_keys(&mut app, "\n");
        answers::refuse_last(&mut app, REFUSED);
        // A dialog with a plan asks for it again.
        press_keys(&mut app, "");
        app
    })
}

fn issue_of_a_note(size: Size) -> App {
    let mut app = noted(size);
    type_keys(&mut app, "I");
    give_draft(&mut app, Ok(note_draft(&with_a_note().1)));
    render(&mut app, size.0, size.1);
    app
}

fn no_issues(size: Size) -> App {
    let mut app = chosen(12)(size);
    app.asks.clear();
    press_keys(&mut app, "n");
    app.asks.clear();
    press(&mut app, control('t'));
    let form = app.form.as_ref().expect("a dialog is open").number;
    let none = OpenIssues {
        issues: Vec::new(),
        has_more: false,
    };
    app.answered(answers::issues(form, Ok(none)));
    app
}

/// A merge of which the repository allows one way only.
fn one_method(size: Size) -> App {
    let mut app = ready(size);
    type_keys(&mut app, "m");
    let form = app.form.as_ref().expect("a dialog is open").number;
    let mut plan = merge_plan();
    plan.methods.truncate(1);
    app.answered(answers::merge_plan(form, Ok(plan)));
    app
}

/// The change of a task whose earlier one was dropped.
fn given_up(size: Size) -> App {
    let mut app = after_keys(Scheme::Dark, size, 6, &["C"]);
    app.asks.clear();
    app
}

/// A task that Nook retries by itself.
fn retried(size: Size) -> App {
    with_text(Scheme::Dark, size, waits_for_retry(), "")
}

/// A task that Nook resumes by itself once its usage limit is over.
fn at_its_limit(size: Size) -> App {
    let waits = resumes_after(Duration::from_hours(3));
    with_text(Scheme::Dark, size, waits, "")
}

/// A push of commits into the pull request that is open.
fn push(size: Size) -> App {
    let mut app = chosen(11)(size);
    type_keys(&mut app, "p");
    let form = app.form.as_ref().expect("a dialog is open").number;
    app.answered(answers::plan(form, Ok(plan(11, Some(40)))));
    app
}

/// Every dialog by its name.
pub(crate) fn dialogs() -> Vec<(&'static str, Make)> {
    vec![
        ("approve", after(review, &["a"])),
        ("approve-unread", asking(chosen(18), "a")),
        ("reject", after(review, &["r"])),
        ("reject-text", after(review, &["rToo slow"])),
        ("recheck", after(review, &["c"])),
        ("recheck-reading", asking(chosen(17), "c")),
        ("more-time", after(failed, &["c"])),
        ("stop", after(chosen(20), &["s"])),
        ("drop", after(review, &["D"])),
        ("cancel", after(chosen(23), &["D"])),
        ("resume", after(failed, &["t", "Keep the old name"])),
        ("resume-asking", asking(failed, "tKeep the old name")),
        ("resume-no-answer", without(failed, "tKeep the old name")),
        ("resume-gone", gone(failed, "t")),
        ("resume-gone-text", gone(failed, "tKeep the old name")),
        ("resume-refused", gone(review, "t")),
        ("resume-refused-text", gone(review, "tKeep the old name")),
        ("retry", after(failed, &["T", "Try again"])),
        ("fix", after(failed, &["f"])),
        ("fix-asking", asking(failed, "f")),
        ("fix-no-plan", without(failed, "f")),
        ("fix-text", after(failed, &["f", "eMore"])),
        ("new-task", after(chosen(12), &["n"])),
        ("new-task-text", after(chosen(12), &["nFix it"])),
        ("new-task-asking", asking(chosen(12), "n")),
        ("new-task-no-agents", without(chosen(12), "n")),
        ("new-task-issues", after(chosen(12), &["n", "\u{14}"])),
        ("new-task-find", after(chosen(12), &["n", "\u{14}", "log"])),
        (
            "new-task-none-found",
            after(chosen(12), &["n", "\u{14}", "zzz"]),
        ),
        ("new-task-no-issue", Box::new(no_issues)),
        (
            "new-task-no-github",
            Box::new(|size| {
                let mut app = after(chosen(12), &["n"])(size);
                app.asks.clear();
                press(&mut app, control('t'));
                answers::refuse_last(&mut app, NO_PLAN);
                app
            }),
        ),
        (
            "new-task-from-issue",
            after(chosen(12), &["n", "\u{14}", "\n"]),
        ),
        (
            "new-task-after",
            after(chosen(12), &["nFix it", "\t\t\t\t\t\t ", " "]),
        ),
        ("change", after(chosen(23), &["C"])),
        ("change-given-up", Box::new(given_up)),
        ("prompt-change", after(chosen(23), &["E", " and 0.4.1"])),
        ("prompt-add", after(retried, &["E", "Keep the old name"])),
        ("prompt-resume", after(at_its_limit, &["E", "Keep it"])),
        ("no-resume", after(at_its_limit, &["s"])),
        ("pull-request", after(chosen(11), &["p"])),
        ("pull-request-asking", asking(chosen(11), "p")),
        ("pull-request-no-plan", without(chosen(11), "p")),
        ("pull-request-push", Box::new(push)),
        ("merge", after(ready, &["m"])),
        ("merge-one-method", Box::new(one_method)),
        ("merge-asking", asking(ready, "m")),
        ("merge-no-plan", without(ready, "m")),
        ("close", after(ready, &["X"])),
        ("issue", Box::new(issue_of_a_note)),
        ("issue-asking", asking(noted, "I")),
        ("issue-no-plan", without(noted, "I")),
        ("add-project", after(projects, &["n"])),
        ("add-project-find", after(projects, &["n", "api"])),
        ("add-project-path", after(projects, &["n", "~/work/x"])),
        ("add-project-asking", asking(projects, "n")),
        ("add-project-no-list", without(projects, "n")),
        ("rename-project", after(projects, &["e"])),
        ("remove-project", after(projects, &["D"])),
        ("stop-project", after(projects, &["s"])),
        (
            "stop-project-reason",
            after(projects, &["sThe disk is full"]),
        ),
    ]
}

/// Every dialog that sends something, after the daemon refused it.
pub(crate) fn refused_dialogs() -> Vec<(&'static str, Make)> {
    let sends = [
        "approve",
        "reject-text",
        "recheck",
        "more-time",
        "stop",
        "drop",
        "cancel",
        "resume",
        "retry",
        "fix",
        "fix-text",
        "new-task-text",
        "new-task-from-issue",
        "prompt-change",
        "prompt-add",
        "no-resume",
        "pull-request",
        "pull-request-push",
        "merge",
        "merge-one-method",
        "close",
        "issue",
        "add-project",
        "add-project-path",
        "remove-project",
        "stop-project-reason",
    ];
    let mut all = dialogs();
    all.retain(|(name, _)| sends.contains(name));
    // A name that did not change is not sent.
    all.push(("rename-project", after(projects, &["e", " 2"])));
    all.into_iter()
        .map(|(name, make)| (name, refused(make)))
        .collect()
}
