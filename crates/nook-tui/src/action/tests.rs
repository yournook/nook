use nook_protocol::pull_request::{PullRequestCheckOutcome, PullRequestState};
use nook_protocol::task::{BeforeResume, Task, TaskState};
use nook_protocol::transition::{Trigger, transitions};

use super::Action;
use crate::app::{App, Bottom};
use crate::fixtures::answers::Asked;
use crate::fixtures::*;
use crate::form::Purpose;
use crate::keys::letter;
use crate::theme::Scheme;

use ratatui::crossterm::event::{Event, KeyCode};

/// The key of what a person can do, and what it is in the transition table.
const TRIGGERS: [(char, &[Trigger]); 7] = [
    ('a', &[Trigger::Approve]),
    ('r', &[Trigger::Reject]),
    ('s', &[Trigger::Interrupted]),
    ('t', &[Trigger::Resume]),
    ('T', &[Trigger::Retry]),
    ('c', &[Trigger::Recheck]),
    ('D', &[Trigger::Drop]),
];

/// The keys of `TRIGGERS`, and those for a pull request: one is allowed where there is
/// something to push, and the others where one is open. `C` and `E` are for a task that has
/// not started, and `f` for one that failed.
const KEYS: [char; 13] = [
    'a', 'r', 's', 'C', 'f', 't', 'T', 'E', 'c', 'p', 'm', 'X', 'D',
];

/// The details of a task in `state`, also of one that is not on the board.
fn details_in(state: TaskState) -> App {
    let overview = task(1, TaskState::Running, "", 1);
    let mut app = app(Scheme::Plain, vec![overview.clone()]);
    render(&mut app, 120, 34);
    open(&mut app, results(&overview), &named);
    put(&mut app, task(1, state, "why", 1));
    app
}

#[test]
fn every_state_offers_what_the_transition_table_allows_and_nothing_else() {
    let place = |key: &char| KEYS.iter().position(|known| known == key);
    for state in states() {
        let in_the_table = |key| {
            let triggers = TRIGGERS.into_iter().find(|(known, _)| *known == key);
            triggers.is_some_and(|(_, triggers)| {
                transitions()
                    .any(|(from, trigger, _)| from == Some(state) && triggers.contains(&trigger))
            })
        };
        let mut allowed = KEYS.to_vec();
        allowed.retain(|&key| match key {
            'p' => state == TaskState::Passed,
            'C' | 'E' => matches!(state, TaskState::Waiting | TaskState::Queued),
            'f' => state == TaskState::Failed,
            // That is only for commits that a person added.
            'c' if state == TaskState::Passed => false,
            _ => in_the_table(key),
        });
        let mut by_key = Vec::new();
        for key in KEYS {
            let mut app = details_in(state);
            app.event(Event::Key(KeyCode::Char(key).into()));
            if app.form.is_some() {
                by_key.push(key);
            } else {
                assert!(matches!(app.bottom, Bottom::Wrong(_)), "{state}: {key}");
            }
        }
        assert_eq!(by_key, allowed, "{state}");

        let mut app = details_in(state);
        let overview = app.spaces.shown().live.tasks().next().unwrap();
        let offered = Action::offered(overview).into_iter().map(letter);
        let mut offered: Vec<char> = offered.collect();
        if matches!(state, TaskState::NeedsReview | TaskState::Passed) {
            // Only here is `t` among what is done less often.
            assert!(offered.ends_with(&['D', 't']), "{state}: {offered:?}");
        } else {
            assert!(offered.is_sorted_by_key(place), "{state}: {offered:?}");
        }
        offered.sort_by_key(place);
        assert_eq!(offered, allowed, "{state}");
        render(&mut app, 120, 34);
        let sections = app.sections();
        let entries = sections.iter().flat_map(|it| &it.entries);
        let listed: Vec<char> = entries.filter_map(|it| it.label.parse().ok()).collect();
        let is_listed = |key: &char| listed.contains(key);
        assert_eq!(
            Vec::from(KEYS.map(|key| is_listed(&key))),
            Vec::from(KEYS.map(|key| allowed.contains(&key))),
            "the list in {state}"
        );
        // The row has nothing else.
        let mut buttons = app.hits.buttons().into_iter();
        let is_there = |key: char| !KEYS.contains(&key) || allowed.contains(&key);
        assert!(
            buttons.all(|(_, key)| key.code.as_char().is_none_or(is_there)),
            "{state}"
        );
    }
}

#[test]
fn an_open_pull_request_can_be_closed_and_also_merged_once_it_is_ready() {
    let running = with_check(github(), "lint", PullRequestCheckOutcome::Running);
    let failed = with_check(github(), "lint", PullRequestCheckOutcome::Failed);
    let closed = in_state(github(), PullRequestState::Closed);
    for (status, keys) in [
        (github(), "mXDt"),
        (running, "XDt"),
        (failed, "fXDt"),
        (closed, "fpDt"),
    ] {
        let shown = format!("{status:?}");
        let offered = Action::offered(&with_status(1, status, 1)).into_iter();
        let offered: String = offered.map(letter).collect();
        assert_eq!(offered, keys, "{shown}");
    }
}

#[test]
fn a_rejected_task_can_run_again_but_is_not_checked_again() {
    let mut rejected = task(1, TaskState::Failed, "The limit has to stay", 1);
    rejected.previous_state = Some(TaskState::NeedsReview);
    let mut app = app(Scheme::Plain, vec![rejected]);
    render(&mut app, 120, 34);

    app.event(Event::Key(KeyCode::Char('c').into()));
    assert!(app.form.is_none());
    assert_eq!(
        app.bottom,
        Bottom::Wrong("You rejected task 1, so it cannot be checked again.".to_owned())
    );

    app.event(Event::Key(KeyCode::Char('T').into()));
    let form = app.form.as_ref().unwrap();
    assert!(matches!(form.purpose, Purpose::Act(Action::Retry, _)));
    assert_eq!(
        form.text.text(),
        "The last attempt was rejected: The limit has to stay"
    );
    assert!(matches!(answers::all(&app.asks)[..], [(_, Asked::Agents)]));
}

/// A task whose conversation could not go on when the user resumed it from `state`.
fn lost(state: TaskState, previous: TaskState) -> Task {
    Task {
        previous_state: Some(TaskState::Running),
        before_resume: Some(Box::new(BeforeResume {
            state,
            reason: "The limit has to stay".to_owned(),
            previous_state: Some(previous),
        })),
        checks_passed: Some(true),
        ..task(1, TaskState::Failed, "The conversation is gone", 1)
    }
}

#[test]
fn a_rejected_task_stays_rejected_when_its_conversation_is_gone() {
    let rejected = lost(TaskState::Failed, TaskState::NeedsReview);
    let mut app = app(Scheme::Plain, vec![rejected]);
    let board = text(&render(&mut app, 120, 34));
    assert!(board.contains("The conversation is gone"), "{board}");

    app.event(Event::Key(KeyCode::Char('c').into()));
    assert_eq!(
        app.bottom,
        Bottom::Wrong("You rejected task 1, so it cannot be checked again.".to_owned())
    );
    app.event(Event::Key(KeyCode::Char('T').into()));
    let form = app.form.as_ref().unwrap();
    assert!(matches!(form.purpose, Purpose::Act(Action::Retry, _)));
    assert_eq!(
        form.text.text(),
        "The last attempt was rejected: The limit has to stay"
    );
}

#[test]
fn a_task_whose_conversation_is_gone_says_what_it_was_if_it_cannot_be_checked_again() {
    let passed = lost(TaskState::Passed, TaskState::Verifying);
    let mut app = app(Scheme::Plain, vec![passed]);
    render(&mut app, 120, 34);
    app.event(Event::Key(KeyCode::Char('c').into()));
    let why = "Task 1 was passed before its conversation could not go on, so it cannot be checked \
               again.";
    assert_eq!(app.bottom, Bottom::Wrong(why.to_owned()));
}

#[test]
fn a_passed_task_says_that_it_cannot_be_checked_again_because_it_passed() {
    let passed = task(1, TaskState::Passed, "every check passed", 1);
    let mut app = app(Scheme::Plain, vec![passed]);
    render(&mut app, 120, 34);
    app.event(Event::Key(KeyCode::Char('c').into()));
    let why = "Task 1 is passed, so it cannot be checked again.";
    assert_eq!(app.bottom, Bottom::Wrong(why.to_owned()));
}

#[test]
fn a_task_whose_conversation_is_gone_says_whether_the_user_rejected_it() {
    use TaskState::{Failed, NeedsReview, Passed, Verifying};
    for (state, previous, name) in [
        (Failed, NeedsReview, "rejected by you"),
        (Passed, Verifying, "failed"),
    ] {
        let overview = lost(state, previous);
        let mut app = app(Scheme::Plain, vec![overview.clone()]);
        render(&mut app, 120, 34);
        open(&mut app, results(&overview), &named);
        let shown = text(&render(&mut app, 120, 34));
        assert!(shown.contains(&format!("✗ {name}")), "{shown}");
    }
}
