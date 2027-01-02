use std::ffi::OsStr;
use std::time::{Duration, Instant};

use nook_protocol::activity::Activity;
use nook_protocol::config::Notify;
use nook_protocol::event::{Event, RecordedEvent, StateChanged};
use nook_protocol::protocol::{Response, Snapshot, TaskActivity};
use nook_protocol::pull_request::event::samples::sample_merge_started;
use nook_protocol::pull_request::merger::samples::sample_status_to_merge;
use nook_protocol::pull_request::{PullRequestState, PullRequestStatus};
use nook_protocol::task::{TaskId, TaskState};

use super::{GATHER, Notifier, is_tmux, why};
use crate::app::{App, Update};
use crate::fixtures::{self, *};
use crate::machine::MachineId;
use crate::theme::{Depth, Scheme, Theme};

use ratatui::crossterm::event::Event as Input;

const API: u64 = 1;
const WEB: u64 = 2;

const ONE: &str = "\x1b]9;nook: web · task 1 failed · Task number 1 · a gate did not pass: \
                   changed\x1b\\\x07";

/// Each project has the running tasks 1 to 3.
fn app() -> App {
    let mut app = App::new(
        spaces(&["api", "web"]),
        machines(),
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
    changed_state(TaskState::Verifying, state)
}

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

/// Until well after the tasks were gathered.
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
    let unknown = "nook does not know for sure what stopped it: changed";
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
        let why = "the pull request was merged, but nook cannot close the task and tries again: \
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
    app.spaces
        .fit(MachineId::FIRST, &[(project("api"), "api".to_owned())]);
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

/// Nook has sent the merge, and GitHub says that it is done.
fn merged(app: &mut App, tasks: &[u64], by_nook: bool) {
    let all = tasks.iter().map(|&id| {
        let started = Event::MergeStarted(sample_merge_started());
        let status = PullRequestStatus {
            state: PullRequestState::Merged,
            ..sample_status_to_merge()
        };
        let seen = Event::PullRequestObserved(Box::new(status));
        to_merge(id, by_nook.then_some(started).into_iter().chain([seen]))
    });
    let tasks_now = all.collect();
    app.daemon(
        WEB,
        Update::Message(Response::Snapshot(Snapshot {
            seq: 1,
            tasks: tasks_now,
        })),
    );
    for &id in tasks {
        let closed = changed_state(TaskState::Passed, TaskState::Merged);
        change(app, WEB, id, closed);
    }
}

#[test]
fn what_nook_merged_is_told_without_a_sound_and_what_a_person_merged_is_not() {
    let mut app = app();
    merged(&mut app, &[1], true);
    let one = "\x1b]9;nook: web · nook merged task 1 · Show the plan on the invoice\x1b\\";
    assert_eq!(sent(&mut app), one);
    assert_eq!(sent(&mut app), "", "once");
    merged(&mut app, &[1, 2], true);
    assert_eq!(sent(&mut app), "\x1b]9;nook: merged 2 tasks\x1b\\");
    merged(&mut app, &[1], false);
    assert_eq!(sent(&mut app), "");

    merged(&mut app, &[1], true);
    change(&mut app, API, 1, to(TaskState::Failed));
    let both = sent(&mut app);
    assert!(both.starts_with(one) && both.ends_with('\x07'), "{both:?}");
    assert!(both.contains("api · task 1 failed"), "{both:?}");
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
