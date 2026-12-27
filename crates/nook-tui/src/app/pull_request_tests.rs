use std::time::Duration;

use nook_core::activity::Activity;
use nook_core::protocol::{Response, TaskActivity};
use nook_core::pull_request::{PullRequestCheckOutcome, PullRequestState, ReviewVerdict};
use nook_core::task::{Task, TaskId, TaskState};
use ratatui::crossterm::event::{Event, KeyCode};

use super::{App, Board, Group, Update};
use crate::fixtures::*;
use crate::theme::Scheme;

fn ids(board: &Board, group: Group) -> Vec<u64> {
    board.column(group).iter().map(|id| id.get()).collect()
}

fn mixed() -> Vec<Task> {
    let asks = with_review(github(), "mika", ReviewVerdict::ChangesRequested, false);
    let failed = with_check(github(), "test", PullRequestCheckOutcome::Failed);
    let runs = with_check(github(), "lint", PullRequestCheckOutcome::Running);
    vec![
        task(1, TaskState::Failed, "test: exit code 1", 60),
        task(2, TaskState::Error, "agent: exit code 1", 60),
        task(3, TaskState::NeedsReview, "a signal", 60),
        with_status(4, asks, 60),
        with_status(5, conflicting(github(), None), 60),
        with_status(6, runs, 60),
        with_status(7, in_state(github(), PullRequestState::Merged), 60),
        task(8, TaskState::Passed, "every check passed", 60),
        task(9, TaskState::Running, "setup finished", 60),
        with_status(10, failed, 60),
        Task {
            previous_state: Some(TaskState::Passed),
            ..task(11, TaskState::Merged, "PR #38", 86400)
        },
    ]
}

#[test]
fn a_pull_request_that_needs_the_user_sorts_with_the_decisions_before_what_failed() {
    let app = app(Scheme::Plain, mixed());

    let board = app.spaces.shown().board();

    // The decisions of the user come first, the newest first, then what failed,
    // and then what went wrong.
    assert_eq!(ids(&board, Group::NeedsYou), [10, 7, 5, 4, 3, 1, 2]);
    assert_eq!(ids(&board, Group::Ready), [8, 6]);
    assert_eq!(ids(&board, Group::Working), [9]);
    // A merged task is not on the board.
    assert_eq!(board.closed, 1);
}

#[test]
fn a_task_whose_drop_was_refused_sorts_with_the_decisions_while_it_waits_or_is_queued() {
    let [_, queued] = queued_and_closed();
    let [_, waiting] = waiting_and_closed();
    let tasks = vec![
        Task {
            id: id(3),
            ..queued
        },
        Task {
            id: id(4),
            ..waiting
        },
        task(5, TaskState::Failed, "test: exit code 1", 60),
    ];
    let app = app(Scheme::Plain, tasks);
    let board = app.spaces.shown().board();
    assert_eq!(ids(&board, Group::NeedsYou), [4, 3, 5]);
}

#[test]
fn the_head_counts_a_pull_request_that_needs_the_user_and_tab_reaches_it() {
    let mut app = app(Scheme::Plain, mixed());
    let screen = text(&render(&mut app, 120, 34));

    assert!(
        screen.lines().next().unwrap().contains("7 need you"),
        "{screen}"
    );
    assert!(
        screen.lines().next().unwrap().contains("1 closed"),
        "{screen}"
    );

    let mut reached = Vec::new();
    for _ in 0..7 {
        app.event(Event::Key(KeyCode::Tab.into()));
        reached.push(app.spaces.shown().selected.unwrap().get());
    }
    assert_eq!(reached, [7, 5, 4, 3, 1, 2, 10]);
}

#[test]
fn a_problem_that_goes_away_brings_the_task_back_to_ready_and_the_choice_follows() {
    let asks = with_review(github(), "mika", ReviewVerdict::ChangesRequested, false);
    let mut app = app(
        Scheme::Plain,
        vec![
            task(1, TaskState::NeedsReview, "a signal", 60),
            with_status(2, asks, 60),
            task(3, TaskState::Passed, "every check passed", 60),
        ],
    );
    render(&mut app, 120, 34);
    app.spaces.shown_mut().select(TaskId::new(2).unwrap());
    assert_eq!(
        app.spaces
            .shown()
            .board()
            .position(app.spaces.shown().selected.unwrap())
            .unwrap()
            .0,
        Group::NeedsYou
    );

    // The agent answered, and Nook pushed.
    let answered = with_review(github(), "mika", ReviewVerdict::ChangesRequested, true);
    observe(&mut app, 2, answered);

    assert_eq!(app.spaces.shown().selected, TaskId::new(2));
    let board = app.spaces.shown().board();
    assert_eq!(
        board.position(TaskId::new(2).unwrap()).unwrap().0,
        Group::Ready
    );
    assert_eq!(ids(&board, Group::NeedsYou), [1]);
    let screen = text(&render(&mut app, 120, 34));
    assert!(screen.contains("1 need you"), "{screen}");

    // And it comes back when the reviewer asks again.
    let again = with_review(
        with_review(github(), "mika", ReviewVerdict::ChangesRequested, true),
        "lee",
        ReviewVerdict::ChangesRequested,
        false,
    );
    observe(&mut app, 2, again);

    assert_eq!(app.spaces.shown().selected, TaskId::new(2));
    assert_eq!(ids(&app.spaces.shown().board(), Group::NeedsYou), [2, 1]);
}

/// Whether the board shows `needle` `seconds` after [`now`].
fn shows(app: &mut App, seconds: u64, needle: &str, size: (u16, u16)) -> bool {
    let at = now() + Duration::from_secs(seconds);
    let screen = text(render_at(app, at, size).backend().buffer());
    screen.contains(needle)
}

#[test]
fn a_card_says_that_the_agent_is_quiet_after_a_minute_until_it_prints_again() {
    for size in [(80, 24), (120, 34)] {
        let running = task(1, TaskState::Running, "setup finished", 600);
        let mut app = app(Scheme::Plain, vec![running]);
        assert!(!shows(&mut app, 3600, "quiet", size), "it never printed");

        act(&mut app, 1, 0, false);
        assert!(!shows(&mut app, 59, "quiet", size));
        assert!(shows(&mut app, 60, "the agent works · quiet 1m", size));
        assert!(shows(&mut app, 240, "the agent works · quiet 4m", size));

        app.clock = now() + Duration::from_secs(240);
        let printed = Response::Activity(TaskActivity {
            task: TaskId::new(1).unwrap(),
            activity: Activity {
                last_output: Some(app.clock),
                last_operation: None,
                waits_for_user: false,
            },
        });
        from_daemon(&mut app, Update::Message(printed));
        assert!(!shows(&mut app, 240, "quiet", size));
        assert!(shows(&mut app, 240, "the agent works", size));
    }
}

#[test]
fn a_conversation_that_waits_needs_the_user_until_the_agent_goes_on() {
    let mut talk = task(2, TaskState::Running, "talk", 600);
    talk.interactive = true;
    let others = [
        task(1, TaskState::NeedsReview, "a signal", 60),
        task(3, TaskState::Failed, "f", 60),
        talk,
    ];
    let mut app = app(Scheme::Plain, others.to_vec());
    app.spaces.shown_mut().select(TaskId::new(2).unwrap());
    assert_eq!(ids(&app.spaces.shown().board(), Group::Working), [2]);

    act(&mut app, 2, 10, true);

    let board = app.spaces.shown().board();
    assert_eq!(ids(&board, Group::NeedsYou), [2, 1, 3]);
    assert_eq!(ids(&board, Group::Working), Vec::<u64>::new());
    assert_eq!(app.spaces.shown().selected, TaskId::new(2));
    for size in [(80, 24), (120, 34)] {
        assert!(shows(&mut app, 0, "waits for you", size));
        assert!(shows(&mut app, 0, "3 need you", size));
        assert!(shows(&mut app, 0, "1/4 running", size), "it has its slot");
    }

    act(&mut app, 2, 0, false);

    let board = app.spaces.shown().board();
    assert_eq!(ids(&board, Group::NeedsYou), [1, 3]);
    assert_eq!(ids(&board, Group::Working), [2]);
    assert!(!shows(&mut app, 0, "waits for you", (120, 34)));
    assert!(shows(&mut app, 0, "talking with you", (120, 34)));
}

#[test]
fn a_merged_task_leaves_the_board_without_a_key_press() {
    let passed = with_status(2, github(), 60);
    let mut app = app(
        Scheme::Plain,
        vec![task(1, TaskState::Failed, "f", 1), passed.clone()],
    );
    render(&mut app, 120, 34);
    app.spaces.shown_mut().select(TaskId::new(2).unwrap());

    put(
        &mut app,
        Task {
            state: TaskState::Merged,
            reason: "PR #40".to_owned(),
            previous_state: Some(TaskState::Passed),
            ..passed
        },
    );

    assert_eq!(
        ids(&app.spaces.shown().board(), Group::Ready),
        Vec::<u64>::new()
    );
    assert_eq!(app.spaces.shown().board().closed, 1);
    // What was chosen moves to the task that is left.
    assert_eq!(app.spaces.shown().selected, TaskId::new(1));
}
