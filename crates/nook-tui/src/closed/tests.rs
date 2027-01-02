use nook_protocol::event::ChangesKept;
use nook_protocol::protocol::{Request, Response};
use nook_protocol::task::{Task, TaskState};
use nook_protocol::worktree::{DropOutcome, Ended};

use crate::app::{App, Bottom};
use crate::fixtures::answers::Asked;
use crate::fixtures::*;
use crate::theme::Scheme;

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::layout::Rect;

const SIZES: [(u16, u16); 2] = [(120, 34), (80, 24)];

fn click_on(app: &mut App, area: Rect) {
    click(app, (area.x, area.y));
}

fn dropped(number: u64, seconds: u64) -> Task {
    let overview = task(number, TaskState::Dropped, "not needed", seconds);
    Task {
        previous_state: Some(TaskState::Failed),
        ..overview
    }
}

fn board(size: (u16, u16)) -> App {
    let tasks = vec![
        task(1, TaskState::Failed, "why", 5),
        task(2, TaskState::NeedsReview, "why", 5),
        dropped(3, 10),
        task(4, TaskState::Cleaned, "merged", 30),
        dropped(5, 20),
    ];
    let mut app = app(Scheme::Plain, tasks);
    render(&mut app, size.0, size.1);
    app
}

fn open_chosen(app: &mut App) {
    let chosen = app.chosen().unwrap();
    let overview = app.spaces.shown().live.task(chosen).unwrap().clone();
    open(app, results(&overview), &named);
}

#[test]
fn v_lists_the_closed_tasks_with_the_last_one_first() {
    for size in SIZES {
        let mut app = board(size);
        let before = app.spaces.shown().selected;
        press_keys(&mut app, "v");
        let shown = screen(&mut app, size);
        assert!(shown.contains("Closed  3 tasks"), "{shown}");
        let mut seen = Vec::new();
        for _ in 0..4 {
            seen.push(app.chosen().unwrap().get());
            press_keys(&mut app, "j");
        }
        assert_eq!(seen, [3, 5, 4, 4]);
        let mut again = app.clone();
        press_keys(&mut again, "v");
        press_keys(&mut app, "q");
        for app in [again, app] {
            assert!(app.closed.is_none());
            assert_eq!(app.chosen(), before);
        }
    }
}

#[test]
fn a_task_opened_from_the_list_goes_back_to_the_list() {
    for size in SIZES {
        for way_back in ["q", "esc", "the cross"] {
            let mut app = board(size);
            press_keys(&mut app, "vj");
            render(&mut app, size.0, size.1);
            press(&mut app, KeyCode::Enter);
            open_chosen(&mut app);
            let details = screen(&mut app, size);
            assert!(!details.contains("Closed  3 tasks"), "{details}");
            assert!(details.contains("not needed"), "{details}");

            match way_back {
                "q" => press_keys(&mut app, "q"),
                "esc" => press(&mut app, KeyCode::Esc),
                _ => {
                    let (_, cross) = app.hits.window();
                    click_on(&mut app, cross);
                }
            }

            assert!(app.details.is_none(), "{way_back}");
            let shown = screen(&mut app, size);
            assert!(shown.contains("Closed  3 tasks"), "{way_back}: {shown}");
            assert_eq!(app.chosen(), Some(id(5)));
        }
    }
}

#[test]
fn a_click_on_a_task_chooses_it_and_one_outside_closes_the_list() {
    for size in SIZES {
        let mut app = board(size);
        press_keys(&mut app, "v");
        render(&mut app, size.0, size.1);
        let row = app.hits.tasks()[2];
        click_on(&mut app, row.0);
        assert_eq!(app.chosen(), Some(row.1));
        click_on(&mut app, Rect::new(0, 0, 1, 1));
        assert!(app.closed.is_none());
    }
}

#[test]
fn more_tasks_than_rows_scroll_to_the_chosen_one() {
    for size in SIZES {
        let closed = (1..=60).map(|number| dropped(number, number)).collect();
        let mut app = app(Scheme::Plain, closed);
        press_keys(&mut app, "vG");
        let shown = screen(&mut app, size);
        assert_eq!(app.chosen(), Some(id(60)));
        assert_eq!(app.hits.tasks().last().unwrap().1, id(60));
        assert!(shown.contains("↓ 0 more"), "{shown}");
        press_keys(&mut app, "g");
        render(&mut app, size.0, size.1);
        assert_eq!(app.hits.tasks()[0].1, id(1));
    }
}

#[test]
fn only_ctrl_with_d_moves_by_half_of_the_height() {
    let closed = (1..=60).map(|number| dropped(number, number)).collect();
    let mut app = app(Scheme::Plain, closed);
    press_keys(&mut app, "v");
    screen(&mut app, SIZES[0]);
    let first = app.chosen();
    press(
        &mut app,
        KeyEvent::new(KeyCode::Char('d'), KeyModifiers::ALT),
    );
    assert_eq!(app.chosen(), first);
    press(
        &mut app,
        KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL),
    );
    assert_ne!(app.chosen(), first);
}

#[test]
fn a_window_without_room_for_a_row_shows_none() {
    for columns in [80, 120] {
        for rows in 1..=12 {
            let mut app = board((columns, rows));
            press_keys(&mut app, "vG");
            let chosen = app.chosen();
            render(&mut app, columns, rows);
            assert_eq!(app.chosen(), chosen);
        }
    }
}

#[test]
fn a_search_finds_only_closed_tasks_while_the_list_is_open() {
    let mut app = board(SIZES[0]);
    press_keys(&mut app, "v/why");
    press(&mut app, KeyCode::Enter);
    assert!(matches!(app.bottom, Bottom::Wrong(_)));
    press_keys(&mut app, "/merged");
    press(&mut app, KeyCode::Enter);
    assert_eq!(app.chosen(), Some(id(4)));

    press(&mut app, KeyCode::Esc);
    assert!(app.search.is_none() && app.closed.is_some());
    press(&mut app, KeyCode::Esc);
    assert!(app.closed.is_none());
}

fn confirm(app: &mut App) -> (u64, crate::form::Purpose, Request) {
    press(app, KeyCode::Enter);
    match app.asks.pop().map(answers::asked) {
        Some((form, Asked::Do(_, purpose, request))) => (form, purpose, *request),
        other => panic!("nothing was asked: {other:?}"),
    }
}

#[test]
fn a_run_from_the_list_goes_back_to_the_board_with_the_task_chosen() {
    for (keys, resumes) in [("vT", false), ("vt", true)] {
        let mut app = board(SIZES[0]);
        press_keys(&mut app, keys);
        render(&mut app, 120, 34);
        let (form, purpose, request) = confirm(&mut app);
        let is_resume = match request {
            Request::RetryTask { task, .. } if task == id(3) => false,
            Request::ResumeTask { task, .. } if task == id(3) => true,
            other => panic!("{other:?}"),
        };
        assert_eq!(is_resume, resumes);
        let running = task(3, TaskState::Preparing, "a slot became free", 0);
        let report = running.clone().into();
        let result = Ok(Box::new(Response::Task(report)));
        app.answered(answers::done(
            form,
            app.spaces.shown().project.clone(),
            purpose,
            result,
        ));
        put(&mut app, running);
        assert!(app.closed.is_none(), "{keys}");
        assert_eq!(app.spaces.shown().selected, Some(id(3)), "{keys}");
    }
}

#[test]
fn a_cleaned_task_cannot_run_again() {
    for keys in ["vGt", "vGT"] {
        let mut app = board(SIZES[0]);
        press_keys(&mut app, keys);
        assert_eq!(app.chosen(), Some(id(4)));
        assert!(app.form.is_none(), "{keys}");
        assert!(matches!(app.bottom, Bottom::Wrong(_)), "{keys}");
    }
}

#[test]
fn dropping_an_open_task_sends_the_note_and_goes_back_to_the_board() {
    let failure = "the teardown exited with code 1, see its log".to_owned();
    let left = "nook could not delete /w/file: Operation not permitted".to_owned();
    let kept = ChangesKept {
        commit: "abcdef0123456789".to_owned(),
        reference: "refs/nook/kept/1/abcdef012345".to_owned(),
    };
    let cases = [
        ("", None, None, Some(left), vec![kept]),
        (
            "too slow",
            Some("too slow".to_owned()),
            Some(failure),
            None,
            Vec::new(),
        ),
    ];
    for (typed, note, teardown_failure, left, kept) in cases {
        let mut app = board(SIZES[0]);
        app.spaces.shown_mut().select(id(1));
        app.settle_details();
        open_chosen(&mut app);
        press_keys(&mut app, &format!("D{typed}"));
        render(&mut app, 120, 34);
        let (form, purpose, request) = confirm(&mut app);
        let Request::DropTask {
            task, note: sent, ..
        } = request
        else {
            panic!("{request:?}");
        };
        assert_eq!((task, sent), (id(1), note));
        let closed = dropped(1, 0);
        let result = Ok(Box::new(Response::TaskDropped(Ended {
            task: Box::new(closed.clone().into()),
            worktree: "/w".into(),
            outcome: DropOutcome::WorktreeRemoved {
                saved: Some("0123456789abcdef".to_owned()),
            },
            teardown_failure: teardown_failure.clone(),
            left: left.clone(),
            kept: kept.clone(),
        })));
        app.answered(answers::done(
            form,
            app.spaces.shown().project.clone(),
            purpose,
            result,
        ));
        put(&mut app, closed);
        assert!(app.details.is_none());
        assert_eq!(app.spaces.shown().selected, Some(id(2)));
        let Bottom::Message(said) = &app.bottom else {
            panic!("{:?}", app.bottom);
        };
        assert!(said.contains("commit 0123456789ab."), "{said}");
        let but = "But the teardown exited with code 1, see its log.";
        assert_eq!(said.contains(but), teardown_failure.is_some(), "{said}");
        let but = "But nook could not delete /w/file: Operation not permitted.";
        assert_eq!(said.contains(but), left.is_some(), "{said}");
        let but =
            "is in commit abcdef012345; look at it with git show refs/nook/kept/1/abcdef012345.";
        assert_eq!(said.contains(but), !kept.is_empty(), "{said}");
    }
}

#[test]
fn a_merged_task_is_in_the_list_with_its_pull_request() {
    let merged = Task {
        previous_state: Some(TaskState::Passed),
        pull_request: Some(crate::fixtures::pull_request(9)),
        prompt: Some("Add a dark mode".to_owned()),
        ..task(9, TaskState::Merged, "PR #38", 2 * 86400)
    };
    let open = task(1, TaskState::Failed, "why", 5);
    for size in SIZES {
        let mut app = app(Scheme::Plain, vec![open.clone(), merged.clone()]);
        render(&mut app, size.0, size.1);
        assert_eq!(app.spaces.shown().board().closed, 1);

        press_keys(&mut app, "v");
        let shown = screen(&mut app, size);

        assert!(shown.contains("Closed  1 task"), "{shown}");
        let row = shown.lines().find(|line| line.contains("Add a dark mode"));
        let row = row.unwrap().split('┃').nth(1).unwrap().trim();
        assert!(row.starts_with("▌✓ 9  Add a dark mode"), "{row}");
        assert!(row.contains("Merged   PR #38"), "{row}");
        assert!(row.ends_with("2d"), "{row}");
    }
}

#[test]
fn a_list_with_nothing_in_it_offers_no_key_to_move() {
    let mut app = app(Scheme::Plain, vec![]);
    render(&mut app, 120, 34);
    press_keys(&mut app, "v");
    let shown = screen(&mut app, (120, 34));
    assert!(shown.contains("No task is closed yet."), "{shown}");

    press_keys(&mut app, " ");
    let menu = screen(&mut app, (160, 60));

    assert!(app.is_covered(), "{menu}");
    assert!(!menu.contains("by half of the list"), "{menu}");
}
