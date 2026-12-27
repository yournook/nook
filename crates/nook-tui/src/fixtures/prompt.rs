//! What a person writes for a task that no agent works on yet, in its dialog and in the details.

use nook_core::event::{Event, Replanned};
use nook_core::prompt::{Expected, NewPrompt};
use nook_core::protocol::Request;
use nook_core::requests::{AskedBy, AskedPart};
use nook_core::task::{Task, TaskState};
use ratatui::crossterm::event::KeyCode;

use super::*;
use crate::app::{App, Bottom};
use crate::prompt_form::seen;
use crate::theme::Scheme;

const ASKED: &str = "Sort the search results\n\nThe newest one is first.";

/// The task 1, which has not started and is asked [`ASKED`].
pub(crate) fn unstarted(state: TaskState) -> Task {
    Task {
        prompt: Some(ASKED.to_owned()),
        ..task(1, state, "waiting for one of 3 slots", 40)
    }
}

/// The task 1, whose gate failed. Nook retries it in 40 seconds.
pub(crate) fn waits_for_retry() -> Task {
    Task {
        prompt: Some(ASKED.to_owned()),
        ..failed_with_retries(0, None)
    }
}

/// The board with `overview`, after `keys`.
pub(crate) fn with_text(scheme: Scheme, size: (u16, u16), overview: Task, keys: &str) -> App {
    let mut app = app(scheme, vec![overview]);
    render(&mut app, size.0, size.1);
    app.spaces.shown_mut().select(id(1));
    app.settle_details();
    app.asks.clear();
    type_keys(&mut app, keys);
    app
}

/// The dialog for a task that has not started, for one from an issue, for a conversation, for a
/// task that Nook retries, and for one that started meanwhile. After that, the board and the
/// details with the key, and everything that a task was asked.
pub(crate) fn prompt_screens(scheme: Scheme, size: (u16, u16)) -> Vec<(&'static str, App)> {
    let shown = |overview, keys: &str| with_text(scheme, size, overview, keys);
    let from_issue = Task {
        prompt: Some(issue(52).text()),
        issue: Some(issue(52)),
        ..unstarted(TaskState::Queued)
    };
    let talks = Task {
        prompt: None,
        interactive: true,
        ..unstarted(TaskState::Queued)
    };
    let mut late = shown(unstarted(TaskState::Queued), "E Keep ties in order.");
    put(&mut late, unstarted(TaskState::Running));
    press(&mut late, KeyCode::Enter);
    let why = "task 1 has started already and is running, so nothing was changed";
    answers::refuse_last(&mut late, why);
    let details = |keys| {
        let overview = waits_for_retry();
        let mut app = shown(overview.clone(), "");
        let mut results = checked(results(&overview), "test", 1, OnFail::Fail);
        results.details.asked.push(AskedPart {
            text: "Keep ties in the order of their names.\nThe test has an example.".to_owned(),
            by: AskedBy::User,
            run: None,
        });
        open(&mut app, results, &named);
        type_keys(&mut app, keys);
        app
    };
    vec![
        ("prompt-change", shown(unstarted(TaskState::Queued), "E")),
        ("prompt-issue", shown(from_issue, "E")),
        ("prompt-talk", shown(talks, "E")),
        ("prompt-add", shown(waits_for_retry(), "EKeep the old name")),
        ("prompt-late", late),
        ("prompt-board", shown(unstarted(TaskState::Queued), "")),
        ("prompt-keys", shown(waits_for_retry(), " ")),
        ("prompt-details", details("")),
        ("prompt-asked", details("o")),
    ]
}

#[test]
fn the_dialogs_say_what_happens_with_a_text() {
    crate::golden::golden_screens(&crate::golden::ALL, prompt_screens);
}

const SIZE: (u16, u16) = (80, 24);

fn start(overview: Task, keys: &str) -> App {
    with_text(Scheme::Plain, SIZE, overview, keys)
}

fn screen(app: &mut App) -> String {
    text(&render(app, SIZE.0, SIZE.1))
}

#[track_caller]
fn assert_shows(app: &mut App, expected: &str) {
    let screen = screen(app);
    assert!(screen.contains(expected), "{expected}\n{screen}");
}

/// Presses `enter`, and returns what the daemon is asked to take then.
#[track_caller]
fn confirm(app: &mut App) -> NewPrompt {
    app.asks.clear();
    press(app, KeyCode::Enter);
    match answers::all(&app.asks).pop() {
        Some((_, Asked::Do(_, _, request))) => match *request {
            Request::EditPrompt { task, new, .. } => {
                assert_eq!(task, id(1));
                new
            }
            other => panic!("{other:?}"),
        },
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
fn a_changed_text_is_sent_with_the_one_that_the_user_saw() {
    for (state, reason, waits) in [
        (TaskState::Queued, "waits", "a slot"),
        (TaskState::Queued, "waiting for memory", "memory"),
        (TaskState::Waiting, "waits", "other tasks"),
    ] {
        let mut app = start(unstarted(state), "E Keep ties.");
        let new = confirm(&mut app);
        assert_eq!(new.text, format!("{ASKED} Keep ties."));
        assert_eq!(new.expects, Some(Expected::Unstarted(Some(ASKED.into()))));

        let reason = reason.to_owned();
        answer(
            &mut app,
            Task {
                reason,
                ..unstarted(state)
            },
        );
        assert!(app.form.is_none());
        let says = format!("Changed what task 1 is asked. It still waits for {waits}.");
        assert_shows(&mut app, &says);
    }
}

#[test]
fn nothing_is_sent_as_long_as_the_text_is_not_changed() {
    let mut app = start(unstarted(TaskState::Queued), "E\n");
    assert_eq!(app.asks.len(), 0);
    assert_shows(&mut app, "Nothing is changed yet.");
}

#[test]
fn what_is_added_for_the_next_retry_starts_empty_and_says_when_it_comes() {
    let mut app = start(waits_for_retry(), "E");
    assert_shows(&mut app, "Add to the next retry of task 1");
    assert_shows(&mut app, "Nook retries the task by itself in 40s.");
    type_keys(&mut app, "Keep it");
    let new = confirm(&mut app);
    assert_eq!(new.text, "Keep it");
    assert_eq!(new.expects, Some(Expected::AutoRetry));

    answer(&mut app, waits_for_retry());
    assert_shows(
        &mut app,
        "The next automatic retry of task 1 gets your text.",
    );

    // It is due, or it waits for a slot.
    let due = Task {
        state_since: now() - Duration::from_mins(1),
        ..waits_for_retry()
    };
    assert_shows(&mut start(due, "E"), "Nook retries the task by itself. Its");
}

#[test]
fn a_task_that_has_started_meanwhile_keeps_the_text_in_the_dialog() {
    let mut app = start(unstarted(TaskState::Queued), "E Keep ties.");
    assert_shows(&mut app, "The agent has not started");
    put(&mut app, unstarted(TaskState::Running));
    assert_shows(&mut app, "The task is running by now");
    let sent = confirm(&mut app);
    answers::refuse_last(&mut app, "task 1 has started already");
    assert_shows(&mut app, "ask 1 has started already");
    assert_shows(&mut app, "The newest one is first. Keep ties.");
    // The daemon refuses it again, because the user has not seen another task.
    assert_eq!(confirm(&mut app), sent);
}

#[test]
fn a_task_that_failed_meanwhile_gets_the_text_for_its_retry_after_the_user_was_told() {
    let mut app = start(unstarted(TaskState::Queued), "E Keep ties.");
    put(&mut app, waits_for_retry());
    let sent = confirm(&mut app);
    assert!(matches!(sent.expects, Some(Expected::Unstarted(_))));
    answers::refuse_last(&mut app, "task 1 waits for an automatic retry now");
    assert_shows(&mut app, "Add to the next retry of task 1");
    let again = confirm(&mut app);
    assert_eq!(again.expects, Some(Expected::AutoRetry));
    assert_eq!(again.text, sent.text);
}

#[test]
fn the_dialog_says_that_somebody_else_changed_the_text_before_it_is_replaced() {
    let says = "This text was changed while the dialog was open";
    let before = Task {
        prompt: Some("Sort\u{1b} them".to_owned()),
        ..unstarted(TaskState::Queued)
    };
    let mut app = start(before.clone(), "E now");
    let shown = screen(&mut app);
    assert!(!shown.contains(says), "{shown}");

    let theirs = |text: Option<&str>| Task {
        prompt: text.map(str::to_owned),
        ..before.clone()
    };
    put(&mut app, theirs(Some("\nSort by name\nand by age")));
    assert_shows(&mut app, says);
    assert_shows(&mut app, "it: Sort by name");
    // It is still said after an error that has nothing to do with it.
    let sent = confirm(&mut app);
    assert_eq!(sent.expects, seen(&before));
    answers::refuse_last(&mut app, "the daemon does not answer");
    assert_shows(&mut app, says);
    assert_eq!(confirm(&mut app).text, sent.text);
    answers::refuse_last(&mut app, "the daemon does not answer");
    put(&mut app, theirs(None));
    assert_shows(&mut app, "nothing");
}

/// The event of a file that says `prompt` for the task of [`unstarted`].
fn replanned(prompt: &str) -> Event {
    let task = unstarted(TaskState::Queued);
    Event::Replanned(Box::new(Replanned {
        from_file: None,
        prompt: Some(prompt.to_owned()),
        issue: task.issue,
        title: task.given_title,
        scope: task.scope,
        branch: task.branch,
        worktree: task.worktree,
    }))
}

#[test]
fn the_dialog_says_that_a_file_changed_the_text() {
    let says = "This text was changed while the dialog was open";
    let mut app = start(unstarted(TaskState::Queued), "E now");
    let before = unstarted(TaskState::Queued).prompt.unwrap();

    happened(&mut app, 1, replanned(&before));
    let shown = screen(&mut app);
    assert!(!shown.contains(says), "{shown}");

    happened(&mut app, 1, replanned("Sort by name"));
    assert_shows(&mut app, says);
    assert_shows(&mut app, "Sort by name");
}

#[test]
fn a_text_after_the_command_is_in_the_dialog() {
    let mut app = start(waits_for_retry(), ":prompt Keep it\n");
    assert_eq!(confirm(&mut app).text, "Keep it");
}

#[test]
fn the_key_is_offered_with_its_word_only_where_a_text_changes_something() {
    let failed = task(1, TaskState::Failed, "test: exit code 1", 60);
    for (overview, word) in [
        (unstarted(TaskState::Queued), Some("E edit")),
        (unstarted(TaskState::Waiting), Some("E edit")),
        (waits_for_retry(), Some("E add")),
        (unstarted(TaskState::Running), None),
        (failed, None),
    ] {
        let state = overview.state;
        let shown = screen(&mut start(overview, ""));
        for button in ["E edit", "E add"] {
            assert_eq!(
                shown.contains(button),
                word == Some(button),
                "{state}\n{shown}"
            );
        }
    }
    let menu = |overview| screen(&mut start(overview, " "));
    assert!(menu(waits_for_retry()).contains("tell the next retry more"));
    assert!(menu(unstarted(TaskState::Queued)).contains("change what it is asked"));
}

#[test]
fn the_key_says_why_it_does_nothing_and_what_to_do_instead() {
    let gates_alone = Task {
        prompt: None,
        ..unstarted(TaskState::Queued)
    };
    let again = Task {
        runs: 2,
        ..unstarted(TaskState::Queued)
    };
    let retries = serde_json::json!({ "comments": ["IC_7"], "began_last": true });
    let by_a_comment = Task {
        rule_retries: serde_json::from_value(retries).unwrap(),
        ..again.clone()
    };
    for (overview, why) in [
        (
            gates_alone,
            "Task 1 has no agent that could be asked something.",
        ),
        (
            by_a_comment,
            "Task 1 is queued for the run that a comment on its pull request asked for, so its \
             text stays.",
        ),
        (
            again,
            "Task 1 is queued for the run that you asked for, so its text stays.",
        ),
        (
            unstarted(TaskState::Running),
            "Task 1 has started already, so what it is asked stays.",
        ),
        (
            task(1, TaskState::Failed, "test: exit code 1", 60),
            "Nook does not start task 1 again by itself. t resumes it with what you write.",
        ),
    ] {
        let app = start(overview, "E");
        assert!(app.form.is_none(), "{why}");
        assert_eq!(app.bottom, Bottom::Wrong(why.to_owned()));
    }
}

#[test]
fn only_a_conversation_can_start_without_a_text() {
    let talks = Task {
        interactive: true,
        ..unstarted(TaskState::Queued)
    };
    let hint = "With an empty field, the agent waits for what you type.";
    assert_shows(&mut start(talks, "E"), hint);
    let shown = screen(&mut start(unstarted(TaskState::Queued), "E"));
    assert!(!shown.contains(hint), "{shown}");
}
