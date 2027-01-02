use std::time::Duration;

use nook_protocol::protocol::{Request, Response};
use nook_protocol::status::IfResumed;
use nook_protocol::task::{Task, TaskState};
use nook_protocol::usage::LimitKind;

use crate::action::Action;
use crate::app::App;
use crate::asker::Got;
use crate::fixtures::answers::Asked;
use crate::fixtures::*;
use crate::form::Purpose;
use crate::theme::Scheme;

use ratatui::crossterm::event::KeyCode;
use ratatui::layout::Rect;

const SIZE: (u16, u16) = (80, 24);
const REJECTED: &str = "The last attempt was rejected: too slow";
const LOOKS: &str = "Looking whether its conversation can go on…";
const GOES_ON: &str = "The conversation goes on: the agent remembers it.";

fn rejected() -> Task {
    Task {
        previous_state: Some(TaskState::NeedsReview),
        ..task(1, TaskState::Failed, "too slow", 1)
    }
}

fn press_and_draw(app: &mut App, keys: &str, size: (u16, u16)) {
    type_keys(app, keys);
    render(app, size.0, size.1);
}

fn after(overview: Task, keys: &str, size: (u16, u16)) -> App {
    let mut app = app(Scheme::Plain, vec![overview]);
    render(&mut app, size.0, size.1);
    press_and_draw(&mut app, keys, size);
    app
}

fn answered(overview: Task, why: Option<&str>) -> App {
    let mut app = after(overview, "t", SIZE);
    give_resume(&mut app, why);
    render(&mut app, SIZE.0, SIZE.1);
    app
}

fn sent(app: &mut App) -> Vec<Request> {
    let all = app.asks.drain(..).map(answers::asked);
    all.filter_map(|(_, asked)| match asked {
        Asked::Do(_, _, request) => Some(*request),
        _ => None,
    })
    .collect()
}

/// Returns whether that asks for a resume, and the prompt.
#[track_caller]
fn run(app: &mut App) -> (bool, Option<String>) {
    app.asks.clear();
    press(app, KeyCode::Enter);
    match &sent(app)[..] {
        [Request::ResumeTask { prompt, .. }] => (true, prompt.clone()),
        [Request::RetryTask { prompt, .. }] => (false, prompt.clone()),
        other => panic!("{other:?}"),
    }
}

#[test]
fn nothing_starts_before_the_daemon_said_what_is_possible() {
    let mut app = after(rejected(), "t", SIZE);
    let shown = screen(&mut app, SIZE);
    assert!(shown.contains(LOOKS), "{shown}");
    assert!(!shown.contains(GOES_ON), "{shown}");

    press(&mut app, KeyCode::Enter);
    let enter = app.hits.button(KeyCode::Enter).unwrap();
    click(&mut app, (enter.x, enter.y));
    assert!(app.form.is_some());
    assert_eq!(sent(&mut app), []);
    assert!(screen(&mut app, SIZE).contains(LOOKS));
}

#[test]
fn an_answer_that_was_not_drawn_yet_cannot_be_confirmed() {
    for (why, resumes) in [(None, true), (Some(GONE), false)] {
        let mut app = after(rejected(), "t", SIZE);
        let answer = resume_answer(&mut app, why);
        app.answered(answer);
        app.asks.clear();
        press(&mut app, KeyCode::Enter);
        assert_eq!(sent(&mut app), [], "{why:?}");
        let shown = screen(&mut app, SIZE);
        assert!(shown.contains("Look at it first."), "{shown}");
        assert_eq!(run(&mut app).0, resumes);
    }
}

/// Protects `docs/task-model.md#what-you-decide-is-about-the-run-that-you-saw`.
#[test]
fn a_retry_in_place_of_a_resume_still_says_that_the_task_ran_again() {
    for is_drawn_before in [false, true] {
        let mut app = answered(rejected(), None);
        press(&mut app, KeyCode::Enter);
        let all = app.asks.drain(..).map(answers::asked);
        let sent = all.filter_map(|(form, asked)| match asked {
            Asked::Do(_, purpose, _) => Some((form, purpose)),
            _ => None,
        });
        let sent = sent.collect::<Vec<_>>()[0];
        let project = app.spaces.shown().project.clone();
        app.answered(answers::ran_again(sent, project, 4));
        if is_drawn_before {
            render(&mut app, SIZE.0, SIZE.1);
        }
        give_resume(&mut app, Some(GONE));
        if !is_drawn_before {
            press(&mut app, KeyCode::Enter);
            assert_eq!(super::tests::sent(&mut app), []);
        }

        let shown = screen(&mut app, SIZE);
        for says in ["Retry task 1?", "ran again since you looked at it"] {
            assert!(shown.contains(says), "{says} {is_drawn_before}: {shown}");
        }
        app.asks.clear();
        press(&mut app, KeyCode::Enter);
        let now = &super::tests::sent(&mut app)[..];
        assert!(
            matches!(now, [Request::RetryTask { run: Some(4), .. }]),
            "{now:?}"
        );
    }
}

#[test]
fn a_task_goes_on_with_what_the_user_wrote_before_and_after_the_answer() {
    let failed = task(1, TaskState::Failed, "exit code 1", 1);
    let with_reason = format!("Keep it\n\n{REJECTED}");
    for (overview, why, sent) in [
        (rejected(), None, (true, "Keep it")),
        (rejected(), Some(GONE), (false, &*with_reason)),
        (failed, Some(GONE), (false, "Keep it")),
    ] {
        let mut app = after(overview, "tKeep ", SIZE);
        give_resume(&mut app, why);
        press_and_draw(&mut app, "it", SIZE);
        assert_eq!(run(&mut app), (sent.0, Some(sent.1.to_owned())));
    }
}

#[test]
fn an_empty_field_sends_no_text() {
    for keys in ["", " "] {
        let mut app = answered(rejected(), None);
        press_and_draw(&mut app, keys, SIZE);
        assert_eq!(run(&mut app), (true, None));
    }
}

#[test]
fn a_task_that_can_only_be_retried_says_why_and_proposes_what_a_retry_does() {
    let mut app = answered(rejected(), Some("its\nrecord is gone"));
    let shown = screen(&mut app, SIZE);
    for says in [
        "Retry task 1?",
        "record is gone.",
        "What the agent changed so far is kept.",
        "it remembers nothing",
        REJECTED,
        "enter Retry",
        "codex",
    ] {
        assert!(shown.contains(says), "{says}: {shown}");
    }
    assert_eq!(run(&mut app), (false, Some(REJECTED.to_owned())));

    let mut app = after(rejected(), "T", SIZE);
    let shown = screen(&mut app, SIZE);
    assert!(!shown.contains("cannot be resumed"), "{shown}");
    assert_eq!(run(&mut app), (false, Some(REJECTED.to_owned())));
}

#[test]
fn a_variable_in_the_way_and_that_the_conversation_goes_on_without_it_have_room() {
    let first = "its conversation goes on once the variable CLAUDE_CODE_OAUTH_TOKEN is removed";
    let why = &format!("{first}; it decides about the login in place of the account \"work\"");
    for state in [TaskState::Failed, TaskState::NeedsReview] {
        for (size, says) in [((60, 24), first), (SIZE, why)] {
            let mut app = after(task(1, state, "why", 1), "t", size);
            give_resume(&mut app, Some(why));
            let shown = screen(&mut app, size);
            let inside = shown.lines().filter_map(|line| line.split('│').nth(1));
            let words: Vec<&str> = inside.flat_map(str::split_whitespace).collect();
            assert!(words.join(" ").contains(says), "{shown}");
        }
    }
}

#[test]
fn a_task_without_any_way_says_what_the_user_can_do_and_offers_nothing() {
    for (state, way_out) in [
        (TaskState::NeedsReview, "reject it"),
        (TaskState::Passed, "talk about it"),
    ] {
        let mut app = answered(task(1, state, "why", 1), Some(GONE));
        let shown = screen(&mut app, SIZE);
        assert!(shown.contains("Task 1 cannot be resumed"), "{shown}");
        assert!(shown.contains(way_out), "{shown}");
        assert!(!shown.contains("enter Resume"), "{shown}");
        assert!(!shown.contains("enter Retry"), "{shown}");
        press(&mut app, KeyCode::Enter);
        assert_eq!(app.asks.len(), 0);
        press(&mut app, KeyCode::Esc);
        assert!(app.form.is_none());
    }
}

#[test]
fn a_task_of_another_machine_names_the_command_for_it() {
    let mut app = app(
        Scheme::Plain,
        vec![task(1, TaskState::NeedsReview, "why", 1)],
    );
    app.here().machine = machine("build");
    render(&mut app, 120, 34);
    type_keys(&mut app, "t");
    give_resume(&mut app, Some("see `nook --host build status 1`"));
    let shown = screen(&mut app, (120, 34));
    let words = shown
        .split_whitespace()
        .filter(|word| !word.starts_with('│'));
    let said = words.collect::<Vec<_>>().join(" ");
    for command in ["status 1", "task retry 1"] {
        let command = format!("`nook --host build {command}`");
        assert!(said.contains(&command), "{command}: {shown}");
    }
}

#[test]
fn what_the_user_wrote_stays_if_nothing_is_possible() {
    for size in [(60, 24), SIZE] {
        let waits = task(1, TaskState::NeedsReview, "why", 1);
        let mut app = after(waits, "tKeep it", size);
        give_resume(&mut app, Some(GONE));
        let shown = screen(&mut app, size);
        assert!(shown.contains("Keep it"), "{shown}");
        assert!(shown.contains("retry 1`"), "{shown}");
    }
}

#[test]
fn an_answer_that_is_an_error_is_said_and_enter_asks_again() {
    let mut app = after(rejected(), "tKeep it", SIZE);
    answers::refuse_last(&mut app, "the daemon does not answer");
    let shown = screen(&mut app, SIZE);
    assert!(shown.contains("he daemon does not answer"), "{shown}");
    assert!(shown.contains("enter Try again"), "{shown}");

    press(&mut app, KeyCode::Enter);
    let asked = answers::all(&app.asks);
    assert!(
        matches!(asked[..], [(_, Asked::Resume(..))]),
        "{}",
        asked.len()
    );
    give_resume(&mut app, None);
    render(&mut app, SIZE.0, SIZE.1);
    assert_eq!(run(&mut app), (true, Some("Keep it".to_owned())));
}

#[test]
fn a_resume_that_is_refused_becomes_a_retry_if_nothing_else_is_possible_anymore() {
    let mut app = answered(rejected(), None);
    press_and_draw(&mut app, "Keep it", SIZE);
    press(&mut app, KeyCode::Enter);
    answers::refuse_last(&mut app, "its record is gone just now");
    give_resume(&mut app, Some("its record is gone"));
    let shown = screen(&mut app, SIZE);
    let why = "It cannot be resumed: its record is gone.";
    assert!(shown.contains(why), "{shown}");
    assert!(!shown.contains("just now"), "{shown}");
    let text = format!("Keep it\n\n{REJECTED}");
    assert_eq!(run(&mut app), (false, Some(text)));

    let mut app = answered(task(1, TaskState::Passed, "why", 1), None);
    press(&mut app, KeyCode::Enter);
    answers::refuse_last(&mut app, "its record is gone just now");
    give_resume(&mut app, Some("its record is gone"));
    let shown = screen(&mut app, SIZE);
    assert!(shown.contains("Task 1 cannot be resumed"), "{shown}");
    assert!(!shown.contains("just now"), "{shown}");
}

#[track_caller]
fn places(app: &mut App, size: (u16, u16)) -> (Rect, usize) {
    let shown = screen(app, size);
    let row = shown.lines().position(|row| row.contains("Keep it"));
    let row = row.unwrap_or_else(|| panic!("{shown}"));
    (app.hits.window().0, row)
}

#[test]
fn nothing_moves_when_the_answer_is_there() {
    let limited = at_limit(1, LimitKind::FiveHours, Duration::from_hours(3));
    let talked = Task {
        prompt: None,
        ..rejected()
    };
    for (overview, keys) in [
        (rejected(), "tKeep it"),
        (task(1, TaskState::Dropped, "why", 1), "vtKeep it"),
        (limited, "tKeep it"),
        (talked, "tKeep it"),
        (task(1, TaskState::NeedsReview, "why", 1), "tKeep it"),
    ] {
        for size in [(60, 24), SIZE, (120, 34)] {
            let open = || after(overview.clone(), keys, size);
            let before = places(&mut open(), size);
            let what = format!("{size:?} {}", overview.state);
            for why in [None, Some("short"), Some(GONE)] {
                let mut app = open();
                give_resume(&mut app, why);
                assert_eq!(places(&mut app, size), before, "{what} {why:?}");
            }
            for error in [GONE.to_owned(), GONE.repeat(9)] {
                let mut app = open();
                answers::refuse_last(&mut app, &error);
                assert_eq!(places(&mut app, size), before, "{what}");
            }
        }
    }
}

#[test]
fn a_reason_of_any_length_leaves_the_dialog_as_large_as_it_was() {
    let size = (120, 50);
    for why in [GONE.to_owned(), GONE.repeat(20)] {
        let mut app = after(task(1, TaskState::Passed, "why", 1), "t", size);
        let before = app.hits.window().0;
        give_resume(&mut app, Some(&why));
        screen(&mut app, size);
        assert_eq!(app.hits.window().0, before);
    }
}

#[test]
fn the_agent_that_has_the_conversation_is_named_as_far_as_there_is_room() {
    let shown = |agent: &str| {
        let mut app = after(rejected(), "t", (60, 24));
        let does = IfResumed {
            agent: agent.to_owned(),
            ..does(false, None)
        };
        give(&mut app, does);
        let shown = screen(&mut app, (60, 24));
        let row = shown.lines().find(|row| row.contains("│ Agent   "));
        row.unwrap_or_else(|| panic!("{shown}")).to_owned()
    };
    let row = shown("codex");
    assert!(
        row.contains("│ Agent   codex  has the conversation "),
        "{row}"
    );
    let long = "claude-for-everything-in-the-shop";
    let row = shown(long);
    assert!(
        row.contains(&format!("│ Agent   {long}  has the … │")),
        "{row}"
    );
}

#[test]
fn the_other_way_is_named_only_where_it_is_offered() {
    for (state, offered) in [(TaskState::Failed, true), (TaskState::Passed, false)] {
        let mut app = answered(task(1, state, "why", 1), None);
        let shown = screen(&mut app, SIZE);
        assert!(shown.contains(GOES_ON), "{shown}");
        assert_eq!(shown.contains("esc, then T,"), offered, "{shown}");
    }
}

fn does(talks: bool, prompt: Option<&str>) -> IfResumed {
    IfResumed {
        agent: "claude".to_owned(),
        talks,
        prompt: prompt.map(str::to_owned),
    }
}

fn give(app: &mut App, does: IfResumed) {
    let mut answer = resume_answer(app, None);
    let Ok(Got::Response(Response::TaskDetails(details))) = &mut answer.got else {
        panic!("it is no answer about a task");
    };
    details.if_resumed = Some(does);
    app.answered(answer);
}

#[test]
fn an_empty_field_says_what_the_agent_gets_then() {
    for prompt in [None, Some("Fix it".to_owned())] {
        for (does, says) in [
            (does(false, None), "lets it go on from where it stopped."),
            (does(true, None), "it is told nothing, and you talk on the"),
            (
                does(false, Some("Keep the\nname")),
                "sends what no agent got yet: Keep the",
            ),
            (
                does(true, Some("Keep it")),
                "sends what no agent got yet: Keep it",
            ),
        ] {
            let overview = Task {
                prompt: prompt.clone(),
                ..rejected()
            };
            let mut app = after(overview, "t", (120, 34));
            give(&mut app, does);
            let shown = screen(&mut app, (120, 34));
            assert!(shown.contains(says), "{says}: {shown}");
            assert_eq!(shown.matches("mpty field").count(), 1, "{shown}");
        }
    }
}

#[test]
fn a_text_that_no_agent_got_moves_nothing_however_long_it_is() {
    for state in [TaskState::Failed, TaskState::NeedsReview] {
        for size in [(60, 24), SIZE, (120, 34)] {
            let mut app = after(task(1, state, "why", 1), "tKeep it", size);
            let before = places(&mut app, size);
            give(&mut app, does(true, Some(&"All of the names. ".repeat(40))));
            assert_eq!(places(&mut app, size), before, "{size:?} {state}");
            let shown = screen(&mut app, size);
            assert!(shown.contains("…"), "{shown}");
            let offers = shown.contains("esc, then T,");
            assert_eq!(offers, state == TaskState::Failed, "{shown}");
        }
    }
}

#[test]
fn a_long_reason_is_cut_before_what_the_user_can_do_instead() {
    let why = |path: &str| format!("the record of its last conversation is gone: {path}");
    let size = (60, 24);
    for (keys, folders) in [("t", 200), ("tKeep it", 30)] {
        let waits = task(1, TaskState::NeedsReview, "why", 1);
        let mut app = after(waits, keys, size);
        give_resume(&mut app, Some(&why(&"/folder".repeat(folders))));
        let shown = screen(&mut app, size);
        assert!(shown.contains("retry 1`"), "{shown}");
        assert!(shown.contains("…; to run its agent"), "{shown}");
        let rows = shown.lines().filter(|row| row.contains("/folder/folder"));
        assert!(rows.count() > 1, "{shown}");
    }
}

#[test]
fn the_changes_of_a_dropped_task_are_on_its_branch() {
    for keys in ["vt", "vT"] {
        let mut app = after(task(1, TaskState::Dropped, "why", 1), keys, SIZE);
        let shown = screen(&mut app, SIZE);
        let says = "What the agent changed is kept on the branch nook/1.";
        assert!(shown.contains(says), "{shown}");
    }
}

#[test]
fn a_resume_after_a_usage_limit_says_when_it_ends() {
    let stopped = at_limit(1, LimitKind::FiveHours, Duration::from_hours(3));
    let mut app = after(stopped.clone(), "t", SIZE);
    let says = "The usage limit ends 11:00. A run before that stops again.";
    assert!(screen(&mut app, SIZE).contains(says));
    give_resume(&mut app, None);
    assert!(screen(&mut app, SIZE).contains(says));
    assert_eq!(run(&mut app), (true, None));

    let mut app = answered(stopped, Some(GONE));
    assert_eq!(
        run(&mut app),
        (false, Some(nook_protocol::retry::AFTER_LIMIT.to_owned()))
    );
}

#[test]
fn a_second_f_leaves_the_fix_and_runs_the_task_as_it_is() {
    let purpose = |app: &App| app.form.as_ref().unwrap().purpose;
    let mut app = after(task(1, TaskState::Failed, "exit code 1", 1), "f", SIZE);
    assert!(matches!(purpose(&app), Purpose::Act(Action::Fix, _)));
    press_and_draw(&mut app, "f", SIZE);
    assert!(matches!(purpose(&app), Purpose::Act(Action::Retry, _)));
    assert_eq!(run(&mut app), (false, None));

    let passed = with_status(1, mika_asks_for_changes(), 60);
    let mut app = after(passed, "f", SIZE);
    press_and_draw(&mut app, "f", SIZE);
    assert!(matches!(purpose(&app), Purpose::Act(Action::Fix, _)));
}
