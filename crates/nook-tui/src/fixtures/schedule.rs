//! The priority of a task and the tasks that it waits for, in the dialogs.

use nook_core::protocol::Request;
use nook_core::queue::{Priority, Reschedule};
use nook_core::scheduler::Work;
use nook_core::task::{Task, TaskId, TaskState};
use ratatui::crossterm::event::{
    Event, KeyCode, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};

use super::*;
use crate::app::{App, Bottom};
use crate::form::Purpose;
use crate::theme::Scheme;
use crate::ui::Does;

fn id(number: u64) -> TaskId {
    TaskId::new(number).unwrap()
}

/// The task `number` with a title, which waits for the tasks in `after`.
fn named_task(number: u64, title: &str, state: TaskState, after: &[u64]) -> Task {
    Task {
        prompt: Some(title.to_owned()),
        after: after.iter().map(|&number| id(number)).collect(),
        ..task(number, state, "why", 60)
    }
}

/// Task 6 waits for a task that was dropped, and task 7 for task 5.
fn tasks() -> Vec<Task> {
    let behind = stuck(6, (1, TaskState::Dropped));
    vec![
        named_task(1, "Try another parser", TaskState::Dropped, &[]),
        named_task(2, "Add a login page", TaskState::Running, &[]),
        named_task(3, "Log requests to a file", TaskState::NeedsReview, &[]),
        named_task(4, "Test the login page", TaskState::Waiting, &[2]),
        named_task(5, "Describe the login", TaskState::Queued, &[]),
        Task {
            prompt: Some("Use the new parser".to_owned()),
            after: vec![id(1)],
            ..behind
        },
        named_task(7, "Translate the docs", TaskState::Waiting, &[5]),
    ]
}

/// The board with task `chosen`, after each of the `steps`, each of which is drawn.
pub(crate) fn after_keys(scheme: Scheme, size: (u16, u16), chosen: u64, steps: &[&str]) -> App {
    let mut app = app(scheme, tasks());
    render(&mut app, size.0, size.1);
    app.spaces.shown_mut().select(id(chosen));
    app.settle_details();
    for keys in steps {
        app.asks.clear();
        press_keys(&mut app, keys);
        render(&mut app, size.0, size.1);
    }
    app
}

/// The keys that lead from the prompt of a new task to its earlier tasks, and open the list.
const TO_THE_LIST: &str = "\t\t\t\t\t\t ";

/// Both dialogs with the priority and the earlier tasks, and the list of the tasks.
pub(crate) fn schedule_screens(scheme: Scheme, size: (u16, u16)) -> Vec<(&'static str, App)> {
    let after = |chosen, steps: &[&str]| after_keys(scheme, size, chosen, steps);
    let two = [
        "n",
        "Release the login",
        TO_THE_LIST,
        " \u{19}\u{19}\u{19} ",
    ];
    let mut new = after(2, &two);
    press(&mut new, KeyCode::Enter);
    vec![
        ("schedule_new", new),
        ("schedule_list", after(2, &two)),
        ("schedule_find", after(2, &["n", "x", TO_THE_LIST, "login"])),
        ("schedule_circle", after(5, &["C", "\t ", " "])),
        ("schedule_change", after(4, &["C"])),
        ("schedule_given_up", after(6, &["C"])),
    ]
}

#[test]
fn the_dialogs_show_when_a_task_starts() {
    crate::golden::golden_screens(&crate::golden::ALL, schedule_screens);
}

const SIZE: (u16, u16) = (80, 24);

fn start(chosen: u64, steps: &[&str]) -> App {
    after_keys(Scheme::Plain, SIZE, chosen, steps)
}

fn press(app: &mut App, code: KeyCode) {
    app.event(Event::Key(code.into()));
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
    let mut asked = answers::all(&app.asks);
    match asked.pop() {
        Some((_, Asked::Do(_, _, request))) if asked.is_empty() => *request,
        other => panic!("{other:?} {asked:?}\n{}", screen(app)),
    }
}

/// The change of task `task` that `enter` sends.
#[track_caller]
fn confirm_change(app: &mut App, task: u64) -> Reschedule {
    match confirm(app) {
        Request::ChangeTask {
            task: changed,
            change,
            ..
        } => {
            assert_eq!(changed, id(task));
            change
        }
        other => panic!("{other:?}"),
    }
}

/// The daemon answers the change that was asked for with the task `changed`.
#[track_caller]
fn answer_change(app: &mut App, changed: Task) {
    let (form, asked) = answers::asked(app.asks.pop().unwrap());
    let Asked::Do(project, purpose, _) = asked else {
        panic!("{asked:?}");
    };
    assert!(matches!(purpose, Purpose::Act(..)));
    let response = Response::Task(changed.into());
    app.answered(answers::done(
        form,
        project,
        purpose,
        Ok(Box::new(response)),
    ));
}

/// What a new task has that `enter` sends: its text, its earlier tasks, and its priority.
#[track_caller]
fn confirm_new(app: &mut App) -> (String, Vec<TaskId>, Priority) {
    match confirm(app) {
        Request::Run(new) => {
            let Work::Prompt(text) = new.work else {
                panic!("a conversation was asked for");
            };
            (text, new.after, new.priority)
        }
        other => panic!("{other:?}"),
    }
}

/// Clicks on the place on the screen that does `does`.
#[track_caller]
fn click(app: &mut App, does: &Does) {
    render(app, SIZE.0, SIZE.1);
    let place = app.hits.places.iter().rev().find(|(_, it)| it == does);
    let area = place.expect("nothing there does that").0;
    app.event(Event::Mouse(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: area.x,
        row: area.y,
        modifiers: KeyModifiers::NONE,
    }));
}

#[test]
fn a_new_task_with_a_prompt_alone_needs_no_other_key() {
    let mut app = start(2, &["n", "Fix it"]);
    let sent = confirm_new(&mut app);
    assert_eq!(sent, ("Fix it".to_owned(), Vec::new(), Priority::Normal));
}

#[test]
fn a_new_task_waits_for_the_two_tasks_that_were_chosen() {
    let mut app = start(2, &["n", "Release", TO_THE_LIST]);
    // The newest is first, and the closed one is not there.
    let list = screen(&mut app);
    let at = |title: &str| list.find(title);
    assert!(at("Translate the docs") < at("Add a login page"), "{list}");
    assert_eq!(at("Try another parser"), None, "{list}");
    assert!(list.contains("needs review"), "{list}");

    press_keys(&mut app, " \u{19}\u{19} ");
    assert_shows(&mut app, "2 chosen");
    press(&mut app, KeyCode::Enter);
    assert_shows(&mut app, "tasks 5, 7");
    press(&mut app, KeyCode::BackTab);
    press(&mut app, KeyCode::Right);
    let sent = confirm_new(&mut app);
    let after = vec![id(5), id(7)];
    assert_eq!(sent, ("Release".to_owned(), after, Priority::Urgent));
}

#[test]
fn the_search_finds_a_task_by_its_title_its_state_and_its_number() {
    for (find, found) in [("REQUESTS", 3), ("needs", 3), ("running", 2), ("7", 7)] {
        let mut app = start(2, &["n", "x", TO_THE_LIST, find, " "]);
        press(&mut app, KeyCode::Enter);
        let (_, after, _) = confirm_new(&mut app);
        assert_eq!(after, [id(found)], "{find}");
    }
    let mut app = start(2, &["n", "x", TO_THE_LIST, "zzz", " "]);
    assert_shows(&mut app, "No open task matches.");
    assert_shows(&mut app, "0 chosen");
}

#[test]
fn a_circle_is_named_in_the_list_which_stays_until_it_is_solved() {
    let mut app = start(5, &["C", "\t ", " "]);
    let circle = "inacircle:task5needstask7needstask5";
    // It takes two rows between the edges of the dialog, and a word can be in both.
    let shows = |app: &mut App| {
        let of_the_dialog = |line: &str| line.split('│').nth(1).map(str::to_owned);
        let rows: String = screen(app).lines().filter_map(of_the_dialog).collect();
        rows.replace(' ', "")
    };
    assert!(shows(&mut app).contains(circle), "{}", screen(&mut app));
    app.asks.clear();
    press(&mut app, KeyCode::Enter);
    assert!(shows(&mut app).contains(circle), "{}", screen(&mut app));
    assert_shows(&mut app, "Task 5 starts after");
    assert_eq!(app.asks.len(), 0);

    // Another choice solves it.
    press_keys(&mut app, " \u{19}\u{19}\u{19} ");
    assert!(!screen(&mut app).contains("circle"));
    press(&mut app, KeyCode::Enter);
    let change = confirm_change(&mut app, 5);
    assert_eq!(change.after, [id(3)]);
}

#[test]
fn the_priority_and_the_earlier_tasks_of_a_task_are_changed_together() {
    let mut app = start(4, &["C"]);
    assert_shows(&mut app, "task 2  Add a login page");
    press(&mut app, KeyCode::Left);
    // The mark goes from task 7 to task 3 and then to task 2.
    press_keys(&mut app, "\t \u{19}\u{19}\u{19} \u{19} ");
    press(&mut app, KeyCode::Enter);
    assert_shows(&mut app, "task 3  Log requests");
    let change = confirm_change(&mut app, 4);
    let expected = Reschedule {
        priority: Some(Priority::Low),
        after: [id(3)].into(),
        not_after: [id(2)].into(),
        agent: None,
    };
    assert_eq!(change, expected);
    answer_change(
        &mut app,
        named_task(4, "Test the login page", TaskState::Waiting, &[3]),
    );
    assert!(app.form.is_none());
    assert_shows(&mut app, "Changed task 4. It waits for other tasks.");
    assert_eq!(app.spaces.shown().selected, Some(id(4)));
}

#[test]
fn the_keys_turn_the_priority_both_ways() {
    for (key, turns) in [
        (
            KeyCode::Right,
            [Some(Priority::Urgent), Some(Priority::Low), None],
        ),
        (
            KeyCode::Left,
            [Some(Priority::Low), Some(Priority::Urgent), None],
        ),
    ] {
        for (steps, expected) in (1..).zip(turns) {
            let mut app = start(4, &["C"]);
            for _ in 0..steps {
                press(&mut app, key);
            }
            if expected.is_some() {
                assert_eq!(confirm_change(&mut app, 4).priority, expected);
            } else {
                app.asks.clear();
                press(&mut app, KeyCode::Enter);
                assert_eq!(app.asks.len(), 0);
                assert_shows(&mut app, "Nothing is changed yet.");
            }
        }
    }
}

#[test]
fn esc_and_a_click_beside_the_list_bring_the_earlier_choice_back() {
    let mut app = start(4, &["C", "\t ", " "]);
    press(&mut app, KeyCode::Esc);
    assert_shows(&mut app, "task 2  Add a login page");
    press_keys(&mut app, "  ");
    assert_shows(&mut app, "2 chosen");
    app.event(Event::Mouse(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: 0,
        row: 12,
        modifiers: KeyModifiers::NONE,
    }));
    assert_shows(&mut app, "task 2  Add a login page");
    assert_shows(&mut app, "Change when task 4 starts");
}

#[test]
fn clicks_choose_the_priority_and_the_earlier_tasks() {
    let mut app = start(4, &["C"]);
    click(&mut app, &Does::Priority(Priority::Urgent));
    click(&mut app, &Does::Row(crate::form::Row::After));
    click(&mut app, &Does::After(id(5)));
    click(&mut app, &Does::After(id(2)));
    press(&mut app, KeyCode::Enter);
    let expected = Reschedule {
        priority: Some(Priority::Urgent),
        after: [id(5)].into(),
        not_after: [id(2)].into(),
        agent: None,
    };
    assert_eq!(confirm_change(&mut app, 4), expected);
}

#[test]
fn the_wheel_moves_the_mark_in_the_list_and_stops_at_its_ends() {
    let wheel = |app: &mut App, kind| {
        render(app, SIZE.0, SIZE.1);
        app.event(Event::Mouse(MouseEvent {
            kind,
            column: 40,
            row: 12,
            modifiers: KeyModifiers::NONE,
        }));
    };
    for (kind, chosen) in [
        (MouseEventKind::ScrollDown, 2),
        (MouseEventKind::ScrollUp, 7),
    ] {
        let mut app = start(2, &["n", "x", TO_THE_LIST]);
        for _ in 0..9 {
            wheel(&mut app, kind);
        }
        press_keys(&mut app, " ");
        press(&mut app, KeyCode::Enter);
        assert_eq!(confirm_new(&mut app).1, [id(chosen)]);
    }
}

#[test]
fn a_task_behind_a_dropped_one_is_freed_with_x() {
    let mut app = start(6, &["C"]);
    assert_shows(&mut app, "Task 1 was dropped, so this one never starts.");
    press_keys(&mut app, "x");
    assert!(!screen(&mut app).contains("never starts"));
    assert_shows(&mut app, "no other task");
    let expected = Reschedule {
        not_after: [id(1)].into(),
        ..Reschedule::default()
    };
    assert_eq!(confirm_change(&mut app, 6), expected);
}

#[test]
fn a_task_behind_a_dropped_one_is_dropped_too_with_its_own_dialog() {
    let mut app = start(6, &["C", "D"]);
    assert_shows(&mut app, "Cancel task 6?");
    match confirm(&mut app) {
        Request::DropTask { task, .. } => assert_eq!(task, id(6)),
        other => panic!("{other:?}"),
    }
}

#[test]
fn the_ways_out_are_there_after_a_cleaned_task_and_not_after_an_open_one() {
    let mut all = tasks();
    all[0].state = TaskState::Cleaned;
    let mut app = app(Scheme::Plain, all);
    render(&mut app, SIZE.0, SIZE.1);
    app.spaces.shown_mut().select(id(6));
    press_keys(&mut app, "C");
    assert_shows(&mut app, "Task 1 was cleaned, so this one never starts.");

    let mut app = start(4, &["C", "xD"]);
    assert_shows(&mut app, "Change when task 4 starts");
    assert_shows(&mut app, "task 2  Add a login page");
}

#[test]
fn a_task_that_starts_while_its_dialog_is_open_says_so_and_keeps_the_choices() {
    let mut app = start(4, &["C"]);
    press(&mut app, KeyCode::Right);
    press_keys(&mut app, "\t \u{19}\u{19} ");
    press(&mut app, KeyCode::Enter);
    put(
        &mut app,
        named_task(4, "Test the login page", TaskState::Running, &[2]),
    );
    confirm_change(&mut app, 4);
    let why = "task 4 is running; only a waiting or queued task can be changed";
    answers::refuse_last(&mut app, why);
    let shown = screen(&mut app);
    assert!(shown.contains("ask 4 is running"), "{shown}");
    assert!(shown.contains("Change when task 4 starts"), "{shown}");
    assert!(shown.contains("tasks 2, 5"), "{shown}");
    let form = app.form.as_ref().unwrap();
    assert_eq!(form.schedule.priority, Priority::Urgent);
}

#[test]
fn a_task_that_has_started_has_no_dialog_for_a_change() {
    let app = start(2, &["C"]);
    assert!(app.form.is_none());
    let why = "Task 2 is running, so it cannot be changed.";
    assert_eq!(app.bottom, Bottom::Wrong(why.to_owned()));
}

#[test]
fn a_closed_task_that_was_unmarked_can_be_marked_again() {
    let mut app = start(6, &["C", "\t ", "another"]);
    assert_shows(&mut app, "Try another parser");
    let listed = |app: &App| -> Vec<TaskId> {
        let tasks = app.tasks_to_wait_for(app.form.as_ref().unwrap());
        tasks.iter().map(|task| task.id).collect()
    };
    press_keys(&mut app, " ");
    assert_eq!(app.form.as_ref().unwrap().schedule.after, [].into());
    assert_eq!(listed(&app), [id(1)]);
    press_keys(&mut app, " ");
    assert_eq!(app.form.as_ref().unwrap().schedule.after, [id(1)].into());
}

#[test]
fn the_list_can_be_drawn_on_every_small_screen() {
    let mut app = start(2, &["n", "x", TO_THE_LIST]);
    for width in 1..=20 {
        for height in 1..=20 {
            render(&mut app, width, height);
        }
    }
    assert_shows(&mut app, "The new task starts after");
}

#[test]
fn the_list_shows_the_state_of_a_task_only_where_it_does_not_cover_its_number() {
    let list = |width| {
        let mut app = start(2, &["n", "x", TO_THE_LIST]);
        let screen = text(&render(&mut app, width, 24));
        let is_there = app.hits.place(&Does::After(id(3))).is_some();
        (is_there, screen)
    };
    let (is_there, screen) = list(30);
    assert!(is_there && screen.contains("needs review"), "{screen}");
    let (is_there, screen) = list(29);
    assert!(is_there && !screen.contains("needs review"), "{screen}");

    assert!(list(16).0);
    assert!(!list(15).0);
}

#[test]
fn a_list_that_does_not_fit_says_how_many_are_above_and_below() {
    let mut app = start(2, &["n", "x", TO_THE_LIST]);
    let shows = |app: &mut App, expected: &str| {
        let screen = text(&render(app, 80, 10));
        assert!(screen.contains(expected), "{expected}\n{screen}");
    };
    shows(&mut app, "↑ 0  ↓ 3 more");
    for _ in 0..9 {
        press(&mut app, KeyCode::Down);
    }
    shows(&mut app, "↑ 3  ↓ 0 more");
    assert!(!screen(&mut app).contains("more"));
}

#[test]
fn the_arrows_move_the_mark_both_ways() {
    let mut app = start(2, &["n", "x", TO_THE_LIST]);
    for code in [KeyCode::Down, KeyCode::Down, KeyCode::Up] {
        press(&mut app, code);
    }
    press_keys(&mut app, " ");
    press(&mut app, KeyCode::Enter);
    assert_eq!(confirm_new(&mut app).1, [id(6)]);
}

#[test]
fn the_wheel_scrolls_a_dialog_without_a_list() {
    let mut app = start(4, &["D"]);
    let mut scrolled = |steps| {
        app.scroll_form(steps);
        app.form.as_ref().unwrap().scroll
    };
    assert_eq!([1, 1, -1, -1, -1].map(&mut scrolled), [1, 2, 1, 0, 0]);
}

#[test]
fn a_task_that_waits_for_nothing_after_the_change_starts() {
    let mut app = start(6, &["C", "x"]);
    confirm_change(&mut app, 6);
    answer_change(
        &mut app,
        named_task(6, "Use the new parser", TaskState::Preparing, &[]),
    );
    assert_shows(&mut app, "Changed task 6. It starts now.");
}

#[test]
fn a_search_that_finds_nothing_says_so_where_the_list_begins() {
    let keys = ["n", "x", TO_THE_LIST, "zebra"];
    let mut app = after_keys(Scheme::Plain, (120, 34), 2, &keys);
    let screen = text(&render(&mut app, 120, 34));
    // The row and the column.
    let place = |text: &str| {
        let mut lines = screen.lines().enumerate();
        lines.find_map(|(row, line)| Some((row, line.split_once(text)?.0.chars().count())))
    };
    let (row, column) = place("find  zebra").expect(&screen);
    let says = place("No open task matches.");
    assert_eq!(says, Some((row + 2, column)), "{screen}");
}
