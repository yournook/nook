use std::ffi::OsStr;
use std::time::{Duration, Instant};

use nook_core::activity::Activity;
use nook_core::config::Notify;
use nook_core::event::{Event, RecordedEvent, StateChanged};
use nook_core::protocol::{Response, Snapshot, TaskActivity};
use nook_core::pull_request::PullRequestState;
use nook_core::retry_stop::RetryStop;
use nook_core::task::{TaskId, TaskState};
use ratatui::crossterm::event::Event as Input;

use super::{GATHER, Notifier, is_tmux, why};
use crate::app::{App, Update};
use crate::fixtures::{self, *};
use crate::theme::{Depth, Scheme, Theme};

/// The numbers of the spaces of `api`, which is shown, and `web`.
const API: u64 = 1;
const WEB: u64 = 2;

const ONE: &str = "\x1b]9;nook: web · task 1 failed · Task number 1 · a gate did not pass: \
                   changed\x1b\\\x07";

/// `api` and `web`, each with the running tasks 1 to 3.
fn app() -> App {
    let mut app = App::new(
        spaces(&["api", "web"]),
        Theme::new(Scheme::Plain, Depth::Exact),
    );
    snapshot(&mut app, API, TaskState::Running);
    snapshot(&mut app, WEB, TaskState::Running);
    app
}

fn snapshot(app: &mut App, number: u64, state: TaskState) {
    let tasks = (1..=3).map(|id| task(id, state, "started", 5)).collect();
    app.daemon(
        number,
        Update::Message(Response::Snapshot(Snapshot { seq: 1, tasks })),
    );
}

fn change(app: &mut App, number: u64, id: u64, change: StateChanged) {
    let recorded = RecordedEvent {
        seq: 2,
        task: TaskId::new(id).unwrap(),
        recorded_at: now(),
        event: Event::StateChanged(change),
    };
    app.daemon(number, Update::Message(Response::Event(Box::new(recorded))));
}

fn to(state: TaskState) -> StateChanged {
    StateChanged {
        from: TaskState::Verifying,
        to: state,
        reason: "changed".to_owned(),
        decision: None,
        retry: None,
        interrupted: false,
        resumes: false,
        or_anew: false,
        conversation_gone: false,
        agent_in_doubt: false,
        back_from: None,
        more_time: Vec::new(),
        usage_limit: None,
        unused: None,
        failure: None,
        auto_retry: false,
        rule: None,
        limit_step: None,
        run_end: None,
        stopped_by: None,
        branch_unread: false,
    }
}

/// Tells the app whether the agent of task 1 of the space `number` waits.
fn waits(app: &mut App, number: u64, waits_for_user: bool) {
    let message = Response::Activity(TaskActivity {
        task: TaskId::new(1).unwrap(),
        activity: Activity {
            last_output: Some(now()),
            last_operation: None,
            waits_for_user,
        },
    });
    app.daemon(number, Update::Message(message));
}

#[test]
fn an_agent_that_begins_to_wait_is_told_once_each_time() {
    let text = "\x1b]9;nook: web · task 1 waits for you · Task number 1\x1b\\\x07";
    let mut app = app();
    for _ in 0..2 {
        waits(&mut app, WEB, false);
        assert_eq!(sent(&mut app), "");
        waits(&mut app, WEB, true);
        waits(&mut app, WEB, true);
        assert_eq!(sent(&mut app), text);
        waits(&mut app, WEB, true);
        assert_eq!(sent(&mut app), "");
    }
    waits(&mut app, WEB, false);
    waits(&mut app, WEB, true);
    waits(&mut app, WEB, false);
    assert_eq!(sent(&mut app), "", "it works again");
}

#[test]
fn an_agent_that_waits_is_not_told_while_its_conversation_is_on_the_screen() {
    let id = |id| TaskId::new(id).unwrap();
    for (open, is_told) in [(1, false), (2, true)] {
        let mut app = app();
        app.open_talk(id(open));
        waits(&mut app, API, true);
        assert_eq!(!sent(&mut app).is_empty(), is_told, "{open}");
        // The same number in another project is another task.
        waits(&mut app, WEB, true);
        assert!(!sent(&mut app).is_empty(), "{open}");
    }

    let mut app = app();
    waits(&mut app, API, true);
    assert_eq!(
        app.notifier.due(&app.spaces, Instant::now(), here()),
        None,
        "it gathers"
    );
    app.open_talk(id(1));
    assert_eq!(app.notifier.time_left(Instant::now()), None);
    assert_eq!(sent(&mut app), "");

    waits(&mut app, API, false);
    app.leave_talk();
    waits(&mut app, API, true);
    assert!(!sent(&mut app).is_empty(), "the user left it");
}

#[test]
fn opening_a_conversation_keeps_what_is_told_about_other_tasks() {
    let mut app = app();
    change(&mut app, WEB, 1, to(TaskState::Failed));
    waits(&mut app, API, true);
    let start = Instant::now();
    assert_eq!(app.notifier.due(&app.spaces, start, here()), None);
    app.open_talk(TaskId::new(1).unwrap());
    assert_eq!(app.notifier.time_left(start), Some(GATHER));
    assert_eq!(sent(&mut app), ONE);
}

/// Everything that is sent from now on, until well after the tasks were gathered.
fn sent(app: &mut App) -> String {
    let start = Instant::now();
    let mut sent = Vec::new();
    for after in [Duration::ZERO, GATHER, GATHER * 2, GATHER * 3] {
        let bytes = app.due(start + after);
        sent.extend(bytes.into_iter().flatten());
    }
    String::from_utf8(sent).unwrap()
}

#[test]
fn a_task_that_begins_to_need_the_user_is_told_once_with_its_project_and_reason() {
    let unknown = "Nook does not know for sure what stopped it: changed";
    for (state, words, why) in [
        (TaskState::NeedsReview, "needs review", "changed"),
        (TaskState::Failed, "failed", "a gate did not pass: changed"),
        (TaskState::Error, "stopped with an error", unknown),
    ] {
        let mut app = app();
        change(&mut app, WEB, 1, to(state));
        let text = format!("\x1b]9;nook: web · task 1 {words} · Task number 1 · {why}\x1b\\\x07");
        assert_eq!(sent(&mut app), text);
        assert_eq!(sent(&mut app), "");
    }
    let mut app = app();
    change(&mut app, WEB, 1, to(TaskState::Running));
    change(&mut app, WEB, 1, to(TaskState::Passed));
    assert_eq!(sent(&mut app), "");
}

#[test]
fn a_pull_request_that_begins_to_need_the_user_is_told() {
    let mut app = fixtures::app(Scheme::Plain, vec![with_status(1, github(), 5)]);
    observe(&mut app, 1, github());
    assert_eq!(sent(&mut app), "");
    observe(&mut app, 1, mika_asks_for_changes());
    let sent = sent(&mut app);
    assert!(sent.contains(" · task 1 needs you · "), "{sent}");
    let why = " · changes were requested on the pull request: by mika\x1b\\\x07";
    assert!(sent.ends_with(why), "{sent}");
}

/// The first try to close it can fail because of something that passes by itself.
#[test]
fn a_merged_task_that_cannot_be_closed_is_told_once_the_second_try_failed() {
    let mut running = with_status(1, github(), 5);
    running.state = TaskState::Running;
    let mut app = fixtures::app(Scheme::Plain, vec![running]);
    // The daemon says it before the event with which the task passed, see `change`.
    tell_not_closed(&mut app, 2, &[(1, None)]);
    observe(&mut app, 1, in_state(github(), PullRequestState::Merged));
    let passed = StateChanged {
        from: TaskState::Running,
        ..to(TaskState::Passed)
    };
    change(&mut app, API, 1, passed);
    assert_eq!(sent(&mut app), "");
    for (why, is_told) in [("it is locked", true), ("it is busy", false)] {
        tell_not_closed(&mut app, 2, &[(1, Some(why))]);
        let sent = sent(&mut app);
        assert_eq!(!sent.is_empty(), is_told, "{sent}");
        let why = "the pull request was merged, but Nook cannot close the task and tries again: \
                   it is locked\x1b\\\x07";
        assert!(sent.is_empty() || sent.ends_with(why), "{sent}");
    }
}

#[test]
fn a_limit_after_which_nook_does_not_go_on_says_why() {
    let stopped = never_resumes("time_unknown");
    assert_eq!(
        why(&stopped, here()),
        "the agent reached a limit of its plan: usage limit · no resume by itself: the end of the \
         limit is not known"
    );
}

#[test]
fn the_first_task_starts_a_fixed_wait_and_all_that_come_within_it_are_one_number() {
    let mut app = app();
    let start = Instant::now();
    assert_eq!(app.notifier.time_left(start), None);
    change(&mut app, API, 1, to(TaskState::Failed));
    assert_eq!(app.notifier.due(&app.spaces, start, here()), None);
    assert_eq!(app.notifier.time_left(start), Some(GATHER));

    let later = start + GATHER.saturating_sub(Duration::from_millis(1));
    change(&mut app, WEB, 1, to(TaskState::Error));
    change(&mut app, WEB, 2, to(TaskState::NeedsReview));
    assert_eq!(app.notifier.due(&app.spaces, later, here()), None);
    let bytes = app.notifier.due(&app.spaces, start + GATHER, here());

    let text = "\x1b]9;nook: 3 tasks need you\x1b\\\x07";
    assert_eq!(bytes.as_deref(), Some(text.as_bytes()));
    assert_eq!(app.notifier.time_left(start), None);
    assert_eq!(sent(&mut app), "");
}

#[test]
fn a_task_that_needs_nobody_anymore_or_whose_project_is_gone_is_left_out() {
    let mut app = app();
    change(&mut app, API, 1, to(TaskState::Failed));
    change(&mut app, API, 1, to(TaskState::Verifying));
    change(&mut app, WEB, 1, to(TaskState::Failed));
    assert_eq!(sent(&mut app), ONE);

    change(&mut app, WEB, 2, to(TaskState::Failed));
    app.spaces.remove(&"web".parse().unwrap());
    assert_eq!(sent(&mut app), "");
}

#[test]
fn what_the_user_did_and_what_a_snapshot_shows_is_not_told() {
    let mut app = app();
    let interrupted = StateChanged {
        interrupted: true,
        ..to(TaskState::Error)
    };
    change(&mut app, WEB, 1, interrupted);
    snapshot(&mut app, API, TaskState::Failed);
    assert_eq!(sent(&mut app), "");
}

#[test]
fn a_fix_that_changed_nothing_is_told_and_the_end_of_a_conversation_is_not() {
    for interactive in [false, true] {
        let mut app = app();
        let status = in_state(github(), PullRequestState::Closed);
        let mut running = with_status(1, status, 5);
        running.state = TaskState::Running;
        running.interactive = interactive;
        let space = app.spaces.by_number_mut(WEB).unwrap();
        space.apply(Response::Snapshot(Snapshot {
            seq: 1,
            tasks: vec![running],
        }));
        let back = StateChanged {
            from: TaskState::Running,
            ..to(TaskState::Passed)
        };
        change(&mut app, WEB, 1, back);
        assert_eq!(sent(&mut app).is_empty(), interactive);
    }
}

/// What is sent when the retries of `web` were stopped, with `rest` after it.
fn no_retries(rest: &str) -> String {
    let why = "Nook stopped the automatic retries: 5 failed in a row, the last one in task 2";
    format!("\x1b]9;nook: web · {why}{rest}\x1b\\\x07")
}

#[test]
fn retries_that_are_stopped_are_told_once_and_not_to_a_ui_that_opens_later() {
    // It hears first that they run, or that they were stopped before.
    let mut app = app();
    tell_retry_stop(&mut app, WEB, None);
    assert_eq!(sent(&mut app), "");
    tell_retry_stop(&mut app, WEB, Some(retry_stop(2)));
    assert_eq!(sent(&mut app), no_retries(""));
    assert_eq!(sent(&mut app), "");

    let mut later = self::app();
    tell_retry_stop(&mut later, WEB, Some(retry_stop(2)));
    assert_eq!(sent(&mut later), "");

    // A daemon that was started again says the same once more, to both.
    for app in [&mut app, &mut later] {
        app.daemon(WEB, Update::Lost("gone".to_owned()));
        snapshot(app, WEB, TaskState::Running);
        tell_retry_stop(app, WEB, Some(retry_stop(2)));
        assert_eq!(sent(app), "");
        // The next stop is another one, also if it came while the daemon was gone.
        let next = RetryStop {
            at: now(),
            ..retry_stop(2)
        };
        tell_retry_stop(app, WEB, Some(next));
        assert_eq!(sent(app), no_retries(""));
    }
}

#[test]
fn retries_that_somebody_allowed_meanwhile_are_not_told() {
    let mut app = app();
    // Nor are those of another project that were stopped before.
    tell_retry_stop(&mut app, API, Some(retry_stop(1)));
    tell_retry_stop(&mut app, WEB, None);
    tell_retry_stop(&mut app, WEB, Some(retry_stop(2)));
    tell_retry_stop(&mut app, WEB, None);
    assert_eq!(sent(&mut app), "");
    // The next ones are told again.
    tell_retry_stop(&mut app, WEB, Some(retry_stop(2)));
    assert_eq!(sent(&mut app), no_retries(""));
}

#[test]
fn stopped_retries_and_the_tasks_of_the_same_moment_are_one_notification() {
    let mut app = app();
    for number in [API, WEB] {
        tell_retry_stop(&mut app, number, None);
    }
    tell_retry_stop(&mut app, WEB, Some(retry_stop(2)));
    change(&mut app, WEB, 2, to(TaskState::Failed));
    assert_eq!(sent(&mut app), no_retries(" · 1 task needs you"));

    tell_retry_stop(&mut app, WEB, None);
    tell_retry_stop(&mut app, WEB, Some(retry_stop(2)));
    change(&mut app, WEB, 1, to(TaskState::Failed));
    change(&mut app, API, 1, to(TaskState::Failed));
    assert_eq!(sent(&mut app), no_retries(" · 2 tasks need you"));

    for number in [API, WEB] {
        tell_retry_stop(&mut app, number, None);
        tell_retry_stop(&mut app, number, Some(retry_stop(2)));
    }
    let two = "\x1b]9;nook: the automatic retries of 2 projects are stopped\x1b\\\x07";
    assert_eq!(sent(&mut app), two);
}

#[test]
fn a_task_that_the_user_looks_at_does_not_keep_the_stop_of_the_retries_from_being_told() {
    let mut app = app();
    tell_retry_stop(&mut app, API, None);
    waits(&mut app, API, true);
    tell_retry_stop(&mut app, API, Some(retry_stop(2)));
    let start = Instant::now();
    assert_eq!(app.notifier.due(&app.spaces, start, here()), None);
    app.open_talk(TaskId::new(1).unwrap());
    assert_eq!(app.notifier.time_left(start), Some(GATHER));
    assert_eq!(sent(&mut app), no_retries("").replace("web", "api"));
}

#[test]
fn while_the_terminal_has_the_focus_there_is_only_the_sound() {
    let mut app = app();
    let mut fail = |event: Option<Input>| {
        if let Some(event) = event {
            app.event(event);
        }
        change(&mut app, WEB, 1, to(TaskState::Verifying));
        change(&mut app, WEB, 1, to(TaskState::Failed));
        sent(&mut app)
    };
    assert_eq!(fail(None), ONE, "never reported");
    assert_eq!(fail(Some(Input::FocusGained)), "\x07");
    assert_eq!(fail(None), "\x07", "it still has it");
    assert_eq!(fail(Some(Input::FocusLost)), ONE);
}

#[test]
fn each_of_the_two_can_be_turned_off() {
    let only_text = ONE.trim_end_matches('\x07');
    for (desktop, sound, expected) in [
        (true, true, ONE),
        (true, false, only_text),
        (false, true, "\x07"),
        (false, false, ""),
    ] {
        let mut app = app();
        app.notifier = Notifier::new(Notify { desktop, sound }, false);
        change(&mut app, WEB, 1, to(TaskState::Failed));
        assert_eq!(sent(&mut app), expected);
    }
}

#[test]
fn no_text_can_end_the_sequence_or_begin_another_one() {
    let evil = "a\x1b\\b\x07c\u{9c}d\x1b]9;e\u{9d}f\r\ng 検索";
    let mut app = app();
    app.spaces.by_number_mut(WEB).unwrap().label = evil.to_owned();
    let mut overview = task(1, TaskState::Running, "started", 5);
    overview.prompt = Some(evil.replace("\r\n", " "));
    app.daemon(
        WEB,
        Update::Message(Response::Snapshot(Snapshot {
            seq: 1,
            tasks: vec![overview],
        })),
    );
    let failed = StateChanged {
        reason: evil.to_owned(),
        ..to(TaskState::Failed)
    };
    change(&mut app, WEB, 1, failed);

    let clean = "a \\b c d ]9;e f g 検索";
    assert_eq!(
        sent(&mut app),
        format!(
            "\x1b]9;nook: {clean} · task 1 failed · {clean} · a gate did not pass: {clean}\x1b\\\x07"
        )
    );
}

#[test]
fn a_long_reason_is_cut() {
    let mut app = app();
    let failed = StateChanged {
        reason: "long ".repeat(1000),
        ..to(TaskState::Failed)
    };
    change(&mut app, WEB, 1, failed);
    let sent = sent(&mut app);
    assert!(sent.ends_with("…\x1b\\\x07"), "{sent}");
    assert!(sent.len() < 400, "{sent}");
}

#[test]
fn in_tmux_the_notification_is_wrapped_and_the_bell_is_not() {
    let mut app = app();
    app.notifier = Notifier::new(Notify::default(), true);
    change(&mut app, WEB, 1, to(TaskState::Failed));
    assert_eq!(
        sent(&mut app),
        "\x1bPtmux;\x1b\x1b]9;nook: web · task 1 failed · Task number 1 · a gate did not pass: \
         changed\x1b\x1b\\\x1b\\\x07"
    );

    let is_tmux =
        |tmux: Option<&str>, term: &str| is_tmux(tmux.map(OsStr::new), Some(OsStr::new(term)));
    assert!(is_tmux(
        Some("/tmp/tmux-501/default,1,0"),
        "screen-256color"
    ));
    assert!(is_tmux(None, "tmux-256color"), "over SSH");
    assert!(!is_tmux(None, "xterm-256color"));
    assert!(!is_tmux(Some(""), "xterm-ghostty"));
}
