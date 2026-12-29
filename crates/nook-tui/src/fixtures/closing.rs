//! Tasks whose pull request was closed without a merge, and what the rules did about them.

use std::time::Duration;

use nook_core::dependency::Holder;
use nook_core::issue::Issue;
use nook_core::protocol::{Response, RulePutOff, TaskNotClosed};
use nook_core::pull_request::{
    AppliedRule, CloseRule, Closing, NotDropped, PullRequestState, RetryComment, RuleReport,
};
use nook_core::queue::Turn;
use nook_core::task::{Task, TaskState};

use super::*;
use crate::app::App;
use crate::theme::Scheme;

/// That a rule about the closed pull request 40 applies.
fn applies(rule: CloseRule, by: &str) -> AppliedRule {
    AppliedRule {
        pull_request: 40,
        rule,
        by: Some(by.to_owned()),
        comment: None,
    }
}

/// That `noor` wrote a comment that has the task done again.
fn wants_it_again() -> AppliedRule {
    let comment = RetryComment {
        id: "IC_7".to_owned(),
        url: "https://github.com/yournook/app/pull/40#issuecomment-7".to_owned(),
        reason: Some("Keep the accounts that\nhave an order".to_owned()),
    };
    AppliedRule {
        comment: Some(Box::new(comment)),
        ..applies(CloseRule::Retry, "noor")
    }
}

fn report(rule: AppliedRule, not_dropped: Option<&str>) -> RuleReport {
    RuleReport {
        rule,
        at: now() - Duration::from_mins(5),
        not_dropped: not_dropped.map(str::to_owned),
    }
}

/// Task 12 from the issue 47 if `has_issue`, whose pull request was closed. Nobody has decided.
fn closed_task(has_issue: bool) -> Task {
    Task {
        prompt: Some("Delete accounts never confirmed".to_owned()),
        issue: has_issue.then(|| issue(47)),
        closing: Some(Box::new(Closing::default())),
        ..with_status(12, in_state(github(), PullRequestState::Closed), 60)
    }
}

/// Like [`closed_task`], but Nook wants to retry the task, which waits for a slot. The drop of the
/// second one was refused.
pub(crate) fn queued_and_closed() -> [Task; 2] {
    let mut retries = serde_json::to_value(failed_with_retries(1, None).retries).unwrap();
    retries["began_last"] = true.into();
    // The retry began, so no other one is planned.
    retries["stop"]["failure"] = serde_json::Value::Null;
    let held = Task {
        state: TaskState::Queued,
        previous_state: Some(TaskState::Failed),
        reason: "nook retried the task by itself, which waits for one of 1 slots".to_owned(),
        retries: serde_json::from_value(retries).unwrap(),
        ..closed_task(true)
    };
    let refused = NotDropped {
        rule: applies(CloseRule::Label, "noor"),
        why: "the worktree was not removed, because it is locked".to_owned(),
        refused: true,
        about_close: false,
    };
    let closing = Closing {
        left: vec![refused],
    };
    let refused = Task {
        closing: Some(Box::new(closing)),
        ..held.clone()
    };
    [held, refused]
}

/// Like [`queued_and_closed`], but each of them has to wait for task 2, which runs, before it can
/// wait for a slot.
pub(crate) fn waiting_and_closed() -> [Task; 2] {
    let mut place = Some(1);
    queued_and_closed().map(|queued| Task {
        state: TaskState::Waiting,
        reason: "a task that it needs is not done".to_owned(),
        held_back_by: vec![Holder {
            task: id(2),
            state: TaskState::Running,
        }],
        turn: Some(Box::new(Turn {
            since: queued.state_since,
            // The second one never starts, so it has none.
            place: place.take(),
            taken_over: None,
            stuck_behind: Vec::new(),
            conflict: None,
            same_files: Vec::new(),
        })),
        ..queued
    })
}

/// Tells the app that the project has one slot, and that it is in use.
fn use_the_only_slot(app: &mut App) {
    let slots = Slots {
        max_parallel: std::num::NonZeroUsize::new(1),
        used: 1,
    };
    from_daemon(app, Update::Message(Response::Slots(slots)));
}

/// The details of `overview`, about which the rules did what `reports` say.
fn details(
    scheme: Scheme,
    size: (u16, u16),
    overview: &Task,
    reports: Vec<RuleReport>,
    keys: &str,
) -> App {
    let mut known = results(overview);
    known.details.closing_rules = reports;
    let mut app = app(scheme, vec![overview.clone()]);
    render(&mut app, size.0, size.1);
    if overview.state.is_closed() {
        // Only the list of the closed tasks has it.
        press_keys(&mut app, "v");
    }
    open(&mut app, known, &named);
    press_keys(&mut app, keys);
    app
}

pub(crate) fn closing_screens(scheme: Scheme, size: (u16, u16)) -> Vec<(&'static str, App)> {
    let mut screens = drop_screens(scheme, size);
    screens.extend(again_screens(scheme, size));
    screens
}

/// What is shown of a rule that drops the task.
fn drop_screens(scheme: Scheme, size: (u16, u16)) -> Vec<(&'static str, App)> {
    let not_planned = || applies(CloseRule::IssueNotPlanned { issue: 47 }, "mika");
    let why = "mika wrote the issue and has no rights in the repository";
    let label = applies(CloseRule::Label, "noor");
    let dropped = Task {
        state: TaskState::Dropped,
        reason: format!("dropped by a rule: {label}"),
        closing: None,
        dropped_by: Some(Box::new(label.clone())),
        previous_state: Some(TaskState::Passed),
        ..closed_task(true)
    };
    let of = |overview: &Task, reports, keys| details(scheme, size, overview, reports, keys);
    let left = || vec![report(not_planned(), Some(why))];
    let left_before = Task {
        closing: Some(Box::new(Closing {
            left: vec![NotDropped {
                rule: not_planned(),
                why: why.to_owned(),
                refused: false,
                about_close: false,
            }],
        })),
        ..closed_task(true)
    };
    let refused = "the worktree was not removed, because it is locked";
    let refused_for = |rules: &[AppliedRule]| {
        let left = rules.iter().map(|rule| NotDropped {
            rule: rule.clone(),
            why: refused.to_owned(),
            refused: true,
            about_close: false,
        });
        let left = left.collect();
        Task {
            closing: Some(Box::new(Closing { left })),
            ..closed_task(true)
        }
    };
    let for_the_label = refused_for(std::slice::from_ref(&label));
    let for_both = refused_for(&[label.clone(), not_planned()]);
    let was_refused = vec![report(label.clone(), Some(refused))];
    let [held, stuck] = queued_and_closed();
    let [held_waiting, stuck_waiting] = waiting_and_closed();
    let on_the_board = [&held_waiting, &stuck_waiting, &held, &stuck].into_iter();
    let on_the_board = { (12..).zip(on_the_board) }.map(|(number, overview)| Task {
        id: id(number),
        ..overview.clone()
    });
    let on_the_board = [task(2, TaskState::Running, "ready", 60)]
        .into_iter()
        .chain(on_the_board)
        .collect();
    let mut queued = of(&held, vec![], "");
    let mut board = app(scheme, on_the_board);
    for app in [&mut queued, &mut board] {
        use_the_only_slot(app);
    }
    let mut put_off = of(&closed_task(true), vec![], "");
    let mut known = results(&closed_task(true));
    let why =
        format!("{label}, but Nook could not drop the task yet, and tries again: the disk is full");
    known.details.rule_put_off = Some(why.clone());
    open(&mut put_off, known, &named);
    press_keys(&mut put_off, "k");
    // The dialog is open already when the daemon says it.
    let mut number_put_off = of(&closed_task(true), vec![], "P");
    tell_put_off(&mut number_put_off, &[(12, &why)]);
    vec![
        ("closing-number-put-off", number_put_off),
        // The details begin with the pull request, and what the rules did is above it.
        ("closing-details", of(&closed_task(true), vec![], "")),
        ("closing-put-off", put_off),
        (
            "closing-refused",
            of(&for_the_label, was_refused.clone(), ""),
        ),
        ("closing-number-refused", of(&for_both, vec![], "P")),
        ("closing-no-issue", of(&closed_task(false), vec![], "")),
        ("closing-queued", queued),
        (
            "closing-queued-refused",
            of(&stuck, was_refused.clone(), ""),
        ),
        ("closing-waiting", of(&held_waiting, vec![], "")),
        (
            "closing-waiting-refused",
            of(&stuck_waiting, was_refused, ""),
        ),
        ("closing-board", board),
        ("closing-left", of(&closed_task(true), left(), "k")),
        ("closing-number", of(&closed_task(true), vec![], "P")),
        ("closing-number-left", of(&left_before, left(), "P")),
        (
            "closing-dropped",
            of(
                &dropped,
                [left(), vec![report(label, None)]].concat(),
                "gjj",
            ),
        ),
    ]
}

/// What the details say of a comment that has the task done again.
fn again_screens(scheme: Scheme, size: (u16, u16)) -> Vec<(&'static str, App)> {
    // The result is not in the pull request that was closed, and the user has not opened another.
    let done = Task {
        closing: None,
        runs: 2,
        ..closed_task(true)
    };
    let long = "it is too long: with it and everything else that was asked for, the agent would \
                get 140 KiB, and it can get 128 KiB";
    let shown = |overview: &Task, not_done, keys| {
        let reports = vec![report(wants_it_again(), not_done)];
        details(scheme, size, overview, reports, keys)
    };
    vec![
        (
            "closing-again-refused",
            shown(&closed_task(true), Some(long), "k"),
        ),
        ("closing-done-again", shown(&done, None, "k")),
    ]
}

/// Tells the app for which tasks the drop by a rule is put off, and why.
fn tell_put_off(app: &mut App, tasks: &[(u64, &str)]) {
    let tasks = tasks.iter().map(|&(task, why)| RulePutOff {
        task: id(task),
        why: why.to_owned(),
    });
    let tasks = tasks.collect();
    from_daemon(app, Update::Message(Response::RulesPutOff { tasks }));
}

/// Tells the app which merged tasks could not be closed, and why.
/// `state_event` is the one of the state that they had.
pub(crate) fn tell_not_closed(app: &mut App, state_event: u64, tasks: &[(u64, Option<&str>)]) {
    let tasks = tasks.iter().map(|&(task, why)| TaskNotClosed {
        task: id(task),
        state_event,
        why: why.map(str::to_owned),
        by_merge: false,
    });
    let tasks = tasks.collect();
    from_daemon(app, Update::Message(Response::TasksNotClosed { tasks }));
}

/// No event says that Nook could not close a merged task, or that this is over.
#[test]
fn what_is_shown_of_a_merged_task_is_read_again_whenever_it_is_not_closed_for_another_reason() {
    let merged = with_status(12, in_state(github(), PullRequestState::Merged), 5);
    let mut app = app(Scheme::Plain, vec![merged]);
    render(&mut app, 120, 34);
    app.open_details();
    app.settle_details();
    let mut is_read_again = |tasks: &[(u64, Option<&str>)]| {
        let before = app.wanted().unwrap().revision;
        tell_not_closed(&mut app, 1, tasks);
        app.wanted().unwrap().revision != before
    };
    assert!(!is_read_again(&[]));
    assert!(is_read_again(&[(12, None)]));
    assert!(!is_read_again(&[(11, Some("a lock")), (12, None)]));
    assert!(is_read_again(&[(12, Some("a lock"))]));
    assert!(!is_read_again(&[(12, Some("a lock"))]));
    assert!(is_read_again(&[(11, Some("a lock"))]));
    assert!(!is_read_again(&[]));
}

/// No event says that a drop is put off, or that this is over.
#[test]
fn what_is_shown_of_a_task_is_read_again_whenever_its_drop_is_put_off_for_another_reason() {
    for has_details in [true, false] {
        let mut app = app(Scheme::Plain, vec![closed_task(true)]);
        render(&mut app, 120, 34);
        if has_details {
            app.open_details();
        }
        app.settle_details();
        let mut is_read_again = |tasks: &[(u64, &str)]| {
            let before = app.wanted().unwrap().revision;
            tell_put_off(&mut app, tasks);
            app.wanted().unwrap().revision != before
        };
        assert!(!is_read_again(&[]));
        assert!(is_read_again(&[(12, "a push")]));
        assert!(!is_read_again(&[(12, "a push")]));
        assert!(!is_read_again(&[(11, "a lock"), (12, "a push")]));
        assert!(is_read_again(&[(11, "a lock"), (12, "a lock")]));
        assert!(is_read_again(&[(11, "a lock")]));
        assert!(!is_read_again(&[]));
    }
}

#[test]
fn the_details_say_how_a_rule_drops_the_task_and_what_the_rules_did() {
    crate::golden::golden_screens(&crate::golden::TWO, closing_screens);
}

#[test]
fn nobody_is_told_how_to_let_a_rule_drop_a_task_that_it_cannot_drop() {
    let by_label = "Nook drops the task by itself";
    let by_issue = "closes its issue as not planned";
    let again = "Nook does the task again by itself";
    let shown = |overview: &Task| {
        ["P", ""].map(|keys| {
            let app = &mut details(Scheme::Plain, (120, 34), overview, vec![], keys);
            let text = text(&render(app, 120, 34));
            [by_label, by_issue, again].map(|hint| text.contains(hint))
        })
    };
    assert_eq!(shown(&closed_task(true)), [[true; 3]; 2]);
    let decided = Task {
        closing: None,
        ..closed_task(true)
    };
    assert_eq!(shown(&decided), [[false; 3]; 2]);
    // The user has to decide about a drop first, but another one still counts.
    let unclear = NotDropped {
        rule: applies(CloseRule::IssueNotPlanned { issue: 47 }, "mika"),
        why: "mika has no rights in the repository".to_owned(),
        refused: false,
        about_close: false,
    };
    let left = Task {
        closing: Some(Box::new(Closing {
            left: vec![unclear],
        })),
        ..closed_task(true)
    };
    assert_eq!(shown(&left), [[true, true, false]; 2]);
    // No rule reads an issue of another repository.
    let elsewhere = Task {
        issue: Some(Issue {
            url: "https://github.com/yournook/other/issues/47".to_owned(),
            ..issue(47)
        }),
        ..closed_task(true)
    };
    assert_eq!(shown(&elsewhere), [[true, false, true]; 2]);
}

/// Its card says when Nook goes on, and the details also say what can drop it before that.
#[test]
fn a_task_that_waits_for_its_limit_shows_its_closed_pull_request_too() {
    let waits = super::limit_wait::resumes_after(Duration::from_hours(3));
    let both = Task {
        id: id(12),
        state: waits.state,
        reason: waits.reason,
        limit_wait: waits.limit_wait,
        stopped_at_limit: waits.stopped_at_limit,
        ..closed_task(true)
    };
    assert!(!crate::card::needs_you(&both));
    let mut board = app(Scheme::Plain, vec![both.clone()]);
    let board = text(&render(&mut board, 120, 34));
    assert!(board.contains("resumes at"), "{board}");

    let mut known = results(&both);
    let why = "Nook could not drop the task yet, and tries again: the disk is full";
    known.details.rule_put_off = Some(why.to_owned());
    let mut shown = app(Scheme::Plain, vec![both.clone()]);
    render(&mut shown, 120, 34);
    open(&mut shown, known, &named);
    // From why it stopped to the pull request.
    press_keys(&mut shown, "jj");
    let shown = text(&render(&mut shown, 120, 34));
    for says in [
        "resumes at",
        "next: the agent, by itself",
        "rules about the closed pull request",
        "Nook drops the task by itself if",
    ] {
        assert!(shown.contains(says), "{says}: {shown}");
    }
}
