//! A task whose agent stopped at a usage limit, and that Nook resumes once that is over: on the
//! board, in the details, and in the dialogs of a person who wants something else.

use nook_protocol::event::StartFailed;
use nook_protocol::next_start::StartReason;
use nook_protocol::prompt::Expected;
use nook_protocol::protocol::{Request, Response};
use nook_protocol::task::{Task, TaskState};
use nook_protocol::usage::LimitKind;

use super::*;
use crate::app::{App, Bottom};
use crate::fixtures::answers::Asked;
use crate::fixtures::by_hand::with_new_commits;
use crate::theme::Scheme;

use ratatui::crossterm::event::KeyCode;

/// The task 1, whose agent stopped a minute ago at a limit that ends in this long, if it said so.
/// `plan` is what comes after that, as it is stored.
fn stopped(plan: &serde_json::Value, ends: Option<Duration>) -> Task {
    let mut stopped = at_limit(1, LimitKind::FiveHours, ends.unwrap_or_default());
    if let (None, Some(stop)) = (ends, &mut stopped.stopped_at_limit) {
        stop.limit.ends_at = None;
    }
    planned(plan, stopped)
}

/// `task`, with `plan` as what comes after its limit, as it is stored.
fn planned(plan: &serde_json::Value, task: Task) -> Task {
    let wait = serde_json::json!({
        "plan": plan,
        "before": null,
        "began_last": false,
        "began_after": null,
        "starts": 0,
        "far_from": null,
    });
    Task {
        limit_wait: serde_json::from_value(wait).unwrap(),
        prompt: Some("Sort the search results".to_owned()),
        ..task
    }
}

/// The task 1, which resumes one minute after its limit, which ends in this long.
pub(crate) fn resumes_after(ends: Duration) -> Task {
    let end = (now() + ends).duration_since(UNIX_EPOCH).unwrap();
    let end = u64::try_from(end.as_millis()).unwrap();
    stopped(&serde_json::json!({ "after": end }), Some(ends))
}

/// The task 1, which Nook does not resume by itself because of `why`, as it is stored.
pub(crate) fn never_resumes(why: &str) -> Task {
    let ends = (why != "time_unknown").then_some(Duration::from_hours(3));
    stopped(&serde_json::json!({ "never": why }), ends)
}

/// The task 1, which was to resume an hour ago.
fn is_due() -> Task {
    was_due(Duration::from_mins(59))
}

/// The task 1, which was to resume this long ago.
fn was_due(ago: Duration) -> Task {
    let over = resumes_after(Duration::ZERO);
    let clock = now() - ago - Duration::from_mins(1);
    let end = clock.duration_since(UNIX_EPOCH).unwrap();
    let end = u64::try_from(end.as_millis()).unwrap();
    planned(&serde_json::json!({ "after": end }), over)
}

/// The task 1, whose limit is over. Its setup failed when Nook resumed it, which it tries again in
/// five minutes.
fn tries_again() -> Task {
    let mut failed = resumes_after(Duration::ZERO);
    failed.reason = "the setup exited with code 3".to_owned();
    failed.stopped_at_limit.as_mut().unwrap().is_last_end = false;
    let now = now().duration_since(UNIX_EPOCH).unwrap().as_millis();
    let now = u64::try_from(now).unwrap();
    let again = serde_json::json!({ "end_ms": now, "at_ms": now + 300_000 });
    planned(&serde_json::json!({ "again": again }), failed)
}

/// The same, but its start failed.
fn could_not_start() -> Task {
    Task {
        start_failed: Some(StartFailed {
            why: StartReason::LimitOver,
            detail: "the worktree is gone".to_owned(),
        }),
        ..is_due()
    }
}

/// The board and the details of a task that waits for its limit, and of one whose agent did not say
/// when that ends. After that, the list of the keys, and the dialogs that keep the task from
/// resuming, that add to what it is told, and that resume it now.
pub(crate) fn limit_wait_screens(scheme: Scheme, size: (u16, u16)) -> Vec<(&'static str, App)> {
    let shown = |overview, keys: &str| with_text(scheme, size, overview, keys);
    let waits = || resumes_after(Duration::from_hours(3));
    let unknown = || never_resumes("time_unknown");
    let details = |overview: Task| {
        let mut app = shown(overview.clone(), "");
        open(&mut app, results(&overview), &named);
        app
    };
    let mut resume = shown(waits(), "t");
    give_resume(&mut resume, None);
    vec![
        ("limit-board", shown(waits(), "")),
        ("limit-details", details(waits())),
        ("limit-unknown", shown(unknown(), "")),
        ("limit-unknown-details", details(unknown())),
        ("limit-keys", shown(waits(), " ")),
        ("limit-no-resume", shown(waits(), "s")),
        ("limit-prompt", shown(waits(), "EKeep the old name")),
        ("limit-resume", resume),
    ]
}

#[test]
fn a_task_at_its_limit_says_when_it_resumes_and_what_a_person_can_do() {
    crate::golden::golden_screens(limit_wait_screens);
}

const SIZE: (u16, u16) = (120, 34);

fn start(overview: Task, keys: &str) -> App {
    with_text(Scheme::Plain, SIZE, overview, keys)
}

fn waiting(keys: &str) -> App {
    start(resumes_after(Duration::from_hours(3)), keys)
}

fn screen(app: &mut App) -> String {
    text(&render(app, SIZE.0, SIZE.1))
}

#[track_caller]
fn assert_shows(app: &mut App, expected: &str) {
    let screen = screen(app);
    assert!(screen.contains(expected), "{expected}\n{screen}");
}

/// Presses `enter`, and returns what the daemon is asked to do then.
#[track_caller]
fn confirm(app: &mut App) -> Request {
    app.asks.clear();
    press(app, KeyCode::Enter);
    match answers::all(&app.asks).pop() {
        Some((_, Asked::Do(_, _, request))) => *request,
        other => panic!("{other:?}\n{}", screen(app)),
    }
}

/// The daemon answers what was sent last with the task as it is now.
#[track_caller]
fn answer(app: &mut App, now: Task) {
    let (form, asked) = answers::asked(app.asks.pop().unwrap());
    let Asked::Do(project, purpose, _) = asked else {
        panic!("{asked:?}");
    };
    let response = Box::new(Response::Task(now.into()));
    app.answered(answers::done(form, project, purpose, Ok(response)));
}

#[test]
fn s_keeps_a_task_from_resuming_after_a_question_and_says_how_it_goes_on() {
    for keys in ["s", ":no-resume\n"] {
        let mut app = waiting(keys);
        assert_eq!(app.asks.len(), 0, "{keys}");
        assert_shows(&mut app, "Keep task 1 from resuming?");
        assert_shows(&mut app, "Nook would resume it by itself at 11:01.");

        let request = confirm(&mut app);
        assert!(
            matches!(&request, Request::DeclineResume { task, .. } if *task == id(1)),
            "{request:?}"
        );
        let declined = never_resumes("declined");
        put(&mut app, declined.clone());
        answer(&mut app, declined);
        assert!(app.form.is_none());
        let said = "Nook does not resume task 1 by itself. t resumes it.";
        assert_shows(&mut app, said);
        assert_shows(&mut app, "no resume by itself: yo…");
    }
}

#[test]
fn the_question_says_what_nook_would_do_as_the_task_is_now() {
    let over = "The limit is over, so it resumes as soon as it can.";
    assert_shows(&mut start(is_due(), "s"), over);
    assert_shows(&mut start(was_due(Duration::ZERO), "s"), over);
    // The limit is over in this moment, and Nook waits a minute more.
    let mut app = start(resumes_after(Duration::ZERO), "s");
    assert_shows(&mut app, "Nook would resume it by itself at 08:01.");
    let failed = "Nook could not resume it yet, and keeps trying.";
    assert_shows(&mut start(could_not_start(), "s"), failed);
    let put_off = with_new_commits(resumes_after(Duration::from_hours(3)));
    let commits = "The new commits in its branch put that off for now.";
    assert_shows(&mut start(put_off, "s"), commits);

    let mut app = waiting("s");
    let runs = Task {
        state: TaskState::Running,
        ..task(1, TaskState::Running, "the limit is over", 1)
    };
    put(&mut app, runs);
    assert_shows(&mut app, "Nook does not plan to resume it anymore.");
    let shown = screen(&mut app);
    assert!(!shown.contains("t resumes it at any time"), "{shown}");
}

#[test]
fn s_says_that_there_is_nothing_to_keep_the_task_from() {
    let mut app = start(never_resumes("declined"), ":no-resume\n");
    assert!(app.form.is_none());
    let why = "Nook does not plan to resume task 1 by itself.";
    assert_eq!(app.bottom, Bottom::Wrong(why.to_owned()));

    // On a task that works, it is still the key that stops it.
    press_keys(&mut app, "\u{1b}");
    let mut works = start(task(1, TaskState::Running, "ready", 60), "s");
    assert!(matches!(confirm(&mut works), Request::StopTask { .. }));
}

#[test]
fn only_a_task_that_resumes_by_itself_offers_not_to() {
    for (overview, offers) in [
        (resumes_after(Duration::from_hours(3)), true),
        (is_due(), true),
        (could_not_start(), true),
        (tries_again(), true),
        (never_resumes("declined"), false),
        (never_resumes("time_unknown"), false),
        (waits_for_retry(), false),
        (task(1, TaskState::Error, "exit code 1", 60), false),
    ] {
        let says = overview.reason.clone();
        let shown = screen(&mut start(overview.clone(), " "));
        let is_there = shown.contains("keep it from resuming");
        assert_eq!(is_there, offers, "{says}\n{shown}");
        let mut app = start(overview.clone(), "");
        open(&mut app, results(&overview), &named);
        let shown = screen(&mut app);
        assert_eq!(shown.contains("s no resume"), offers, "{says}\n{shown}");
    }
}

#[test]
fn a_person_reads_in_which_way_the_task_waits_and_whether_it_needs_them() {
    for (overview, says, needs) in [
        (
            resumes_after(Duration::from_hours(3)),
            "usage limit · resumes at 11:01",
            false,
        ),
        (is_due(), "usage limit · resume due at 07:01", false),
        (
            could_not_start(),
            "no resume yet: the worktree is gone · usage limit",
            true,
        ),
        (
            never_resumes("time_unknown"),
            "no resume by itself: the end of the limit is not known · usage limit",
            true,
        ),
        (
            never_resumes("same_limit"),
            "no resume by itself: it stopped at the same limit again · usage limit",
            true,
        ),
        (
            never_resumes("no_progress"),
            "no resume by itself: it got no further in 3 starts · usage limit",
            true,
        ),
        (
            tries_again(),
            "the setup exited with code 3 · resumes at 08:05",
            false,
        ),
    ] {
        let mut app = start(overview.clone(), "");
        let shown = screen(&mut app);
        assert_eq!(shown.contains("1 need you"), needs, "{says}\n{shown}");
        // The card has room for a part of it only.
        open(&mut app, results(&overview), &named);
        assert_shows(&mut app, says);
    }
}

#[test]
fn the_narrowest_card_still_says_when_the_task_resumes() {
    let fitted = |overview: &Task, room| crate::card::fit_reason(overview, here(), room, true);
    let waits = resumes_after(Duration::from_hours(3));
    assert_eq!(fitted(&waits, 30), "usage limit · resumes at 11:01");
    assert_eq!(fitted(&waits, 29), "resumes at 11:01");
    assert_eq!(fitted(&waits, 14), "resumes 11:01");
    assert_eq!(
        fitted(&resumes_after(Duration::from_hours(27)), 14),
        "Sat 11:01"
    );
    for room in 0..40 {
        let text = fitted(&waits, room);
        assert!(crate::text::width(&text) <= room, "{room}: {text}");
        assert_eq!(text.contains("11:01"), room >= 5, "{room}: {text}");
    }
}

#[test]
fn what_is_added_for_the_resume_says_when_the_agent_gets_it() {
    let mut app = waiting("E");
    assert_shows(&mut app, "Add to what task 1 is told when it resumes");
    let when = "Nook resumes the task by itself at 11:01, once the usage limit is over.";
    assert_shows(&mut app, when);
    assert_shows(&mut app, "The task does not resume earlier. t does that.");
    type_keys(&mut app, "Keep it");
    match confirm(&mut app) {
        Request::EditPrompt { new, .. } => {
            assert_eq!(new.text, "Keep it");
            assert_eq!(new.expects, Some(Expected::AutoRetry));
        }
        other => panic!("{other:?}"),
    }
    answer(&mut app, resumes_after(Duration::from_hours(3)));
    let said = "The agent of task 1 gets your text when Nook resumes it.";
    assert_shows(&mut app, said);

    for due in [is_due(), was_due(Duration::ZERO)] {
        let mut app = start(due, "E");
        assert_shows(&mut app, "Nook resumes the task by itself. Its agent then");
    }
    // The limit is over, and the last start failed.
    let mut app = start(tries_again(), "E");
    assert_shows(
        &mut app,
        "Nook resumes the task by itself at 08:05. Its agent",
    );
    assert_shows(&mut waiting(" "), "add to what it is told");
}

#[test]
fn a_resume_before_the_end_of_the_limit_says_that_nook_does_it_by_itself_later() {
    let by_itself = "Nook resumes it by itself after that.";
    let mut app = waiting("t");
    give_resume(&mut app, None);
    let shown = screen(&mut app).replace(['│', '\n'], " ");
    let shown = shown.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(shown.contains(by_itself), "{shown}");

    let mut app = start(never_resumes("declined"), "t");
    give_resume(&mut app, None);
    let shown = screen(&mut app);
    assert!(shown.contains("The usage limit ends"), "{shown}");
    assert!(!shown.contains("Nook resumes it"), "{shown}");

    // Nobody knows whether it is over, so the dialog cannot say that it is.
    let mut app = start(never_resumes("time_unknown"), "t");
    give_resume(&mut app, None);
    assert_shows(&mut app, "The usage limit ends at an unknown time.");
}
