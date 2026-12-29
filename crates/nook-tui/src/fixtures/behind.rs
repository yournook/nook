//! The dialog about the tasks that wait for one that was dropped or cleaned.

use nook_core::behind::{Behind, Way};
use nook_core::protocol::{Request, Response};
use nook_core::task::{Task, TaskId, TaskState};
use ratatui::crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers, MouseEventKind};

use super::*;
use crate::action::Action;
use crate::app::{App, Bottom, Link};
use crate::asker::{Answer, Ask, Got, Then, Want};
use crate::behind::{AboutBehind, Step, Wants};
use crate::form::Purpose;
use crate::session::Command;
use crate::theme::Scheme;
use crate::ui::Does;

const SIZE: (u16, u16) = (80, 24);

/// Something that a user does.
type Doing = fn(&mut App);

fn titled(number: u64, title: &str, state: TaskState) -> Task {
    Task {
        prompt: Some(title.to_owned()),
        ..task(number, state, "why", 60)
    }
}

/// The task `number`, which waits for the task `on` and is stuck behind the Dropped task 1.
fn waiting(number: u64, title: &str, on: (u64, TaskState)) -> Task {
    Task {
        prompt: Some(title.to_owned()),
        after: vec![id(on.0)],
        ..stuck(number, on)
    }
}

/// The task `number`, which is stuck behind the Dropped task `on`.
fn stuck_behind(number: u64, on: u64) -> Task {
    let mut task = waiting(number, "Wait for another one", (on, TaskState::Dropped));
    task.turn.as_mut().unwrap().stuck_behind[0].task = id(on);
    task
}

/// Tasks 2 and 3 wait for the Dropped task 1, and task 4 waits for task 2. Of the others, all
/// but the last one are open.
fn tasks() -> Vec<Task> {
    vec![
        titled(1, "Try another parser", TaskState::Dropped),
        waiting(2, "Use the new parser", (1, TaskState::Dropped)),
        waiting(3, "Measure the new parser", (1, TaskState::Dropped)),
        waiting(4, "Describe the new parser", (2, TaskState::Waiting)),
        titled(5, "Add a login page", TaskState::Running),
        titled(6, "Log requests to a file", TaskState::NeedsReview),
        titled(7, "Keep the old parser", TaskState::Queued),
        titled(8, "Translate the docs", TaskState::Merged),
    ]
}

/// The board with these `tasks` and the task `chosen`.
fn board_of(scheme: Scheme, size: (u16, u16), tasks: Vec<Task>, chosen: u64) -> App {
    let mut app = app(scheme, tasks);
    render(&mut app, size.0, size.1);
    app.spaces.shown_mut().select(id(chosen));
    app.settle_details();
    app.asks.clear();
    app
}

fn board(chosen: u64) -> App {
    board_of(Scheme::Plain, SIZE, tasks(), chosen)
}

/// What the daemon answers to a client that did not see the tasks behind the task `number` as
/// `app` knows them.
fn shown_behind(app: &App, about: &AboutBehind) -> Response {
    let space = app.spaces.by_project(&about.project).unwrap();
    let behind = Behind::of(about.id, space.live.tasks());
    let title = |id| space.live.task(id).unwrap().title().clone();
    let titles = behind.all().map(title).collect();
    Response::Behind { behind, titles }
}

/// What was asked last, which is about the tasks behind another one.
#[track_caller]
fn asked(app: &mut App) -> (AboutBehind, Request) {
    match app.asks.pop() {
        Some(Ask {
            want: Want::Daemon(request),
            then: Then::Behind(about),
        }) => (about, *request),
        other => panic!("{other:?}\n{}", now_shown(app)),
    }
}

fn answer(app: &mut App, about: AboutBehind, got: Result<Response, &str>) {
    let got = got.map(Got::Response).map_err(str::to_owned);
    let then = Then::Behind(about);
    app.answered(Answer { then, got });
}

/// The daemon answers which tasks wait, as `app` knows them.
#[track_caller]
fn answer_with_the_tasks(app: &mut App) {
    let (about, _) = asked(app);
    let response = shown_behind(app, &about);
    answer(app, about, Ok(response));
}

fn now_shown(app: &mut App) -> String {
    screen(app, SIZE)
}

#[track_caller]
fn assert_shows(app: &mut App, expected: &str) {
    let screen = now_shown(app);
    assert!(screen.contains(expected), "{expected}\n{screen}");
}

/// The dialog about these `tasks` behind the task 1, after each of `steps`, each of which is
/// drawn.
fn opened(scheme: Scheme, size: (u16, u16), tasks: Vec<Task>, steps: &[&str]) -> App {
    let mut app = board_of(scheme, size, tasks, 2);
    type_keys(&mut app, "B");
    answer_with_the_tasks(&mut app);
    render(&mut app, size.0, size.1);
    for keys in steps {
        type_keys(&mut app, keys);
        render(&mut app, size.0, size.1);
    }
    app
}

/// The dialog about the tasks 2, 3, and 4 after `steps`.
pub(crate) fn stuck_dialog(scheme: Scheme, size: (u16, u16), steps: &[&str]) -> App {
    opened(scheme, size, tasks(), steps)
}

fn dialog(steps: &[&str]) -> App {
    stuck_dialog(Scheme::Plain, SIZE, steps)
}

/// `count` tasks that wait for the Dropped task 1, from task 2 on.
fn many_behind(count: u64) -> Vec<Task> {
    let behind = |number| {
        let title = format!("Step number {number}");
        waiting(number, &title, (1, TaskState::Dropped))
    };
    let first = titled(1, "Try another parser", TaskState::Dropped);
    [first]
        .into_iter()
        .chain((2..2 + count).map(behind))
        .collect()
}

/// Chooses the task `number` in the open list of the closed ones.
fn choose_closed(app: &mut App, number: u64) {
    let card = card_of(app, number);
    app.select_closed(crate::closed::Chosen::Task(card));
}

/// Whether the dialog is open, and at which step.
fn step(app: &App) -> Option<Step> {
    app.behind.as_ref().map(|form| form.step)
}

/// The request that asks which tasks wait for the task `number` of `app`.
fn asks_for(number: u64) -> Request {
    Request::PlanBehind {
        project: name("app"),
        task: id(number),
        way: None,
        seen: None,
    }
}

/// The request that takes `way` for the tasks 2, 3, and 4.
fn takes(way: Way) -> Request {
    Request::PlanBehind {
        project: name("app"),
        task: id(1),
        way: Some(way),
        seen: Some(Behind {
            direct: vec![id(2), id(3)],
            through: vec![id(4)],
        }),
    }
}

/// That the tasks with these `numbers` were changed.
fn changed_tasks(numbers: &[u64]) -> Response {
    let report = |&number| task(number, TaskState::Queued, "why", 1).into();
    Response::BehindChanged {
        tasks: numbers.iter().map(report).collect(),
    }
}

pub(crate) fn behind_screens(scheme: Scheme, size: (u16, u16)) -> Vec<(&'static str, App)> {
    let after = |steps: &[&str]| stuck_dialog(scheme, size, steps);
    let mut refused = after(&["w", "\n"]);
    let (about, _) = asked(&mut refused);
    let why = "task 7 is merged; only an open task can be waited for";
    answer(&mut refused, about, Err(why));
    vec![
        ("behind", after(&[])),
        ("behind-many", opened(scheme, size, many_behind(20), &["j"])),
        ("behind-other", after(&["w"])),
        ("behind-other-refused", refused),
        ("behind-drop-all", after(&["D"])),
        ("behind-sending", after(&["D", "\n"])),
    ]
}

#[test]
fn the_dialog_shows_which_tasks_wait_and_what_each_way_changes() {
    crate::golden::golden_screens(&crate::golden::ALL, behind_screens);
}

/// Lets the user do `action` with the chosen task, and answers that it was done.
#[track_caller]
fn act(app: &mut App, action: Action) {
    press(app, crate::keys::default_of(action.key()));
    now_shown(app);
    app.asks.clear();
    press(app, KeyCode::Enter);
    let (form, asked) = answers::asked(app.asks.pop().expect("nothing was asked"));
    assert!(
        matches!(&asked, Asked::Do(_, Purpose::Act(done, _), _) if *done == action),
        "{asked:?}"
    );
    let done = answers::granted(app, form, asked);
    app.asks.clear();
    app.answered(done);
}

#[test]
fn after_a_drop_the_dialog_opens_if_others_wait_for_the_task() {
    let mut all = tasks();
    all[0] = titled(1, "Try another parser", TaskState::NeedsReview);
    let mut app = board_of(Scheme::Plain, SIZE, all.clone(), 1);
    act(&mut app, Action::Drop);
    let (about, request) = asked(&mut app);
    assert_eq!(request, asks_for(1));
    assert_eq!(about.wants, Wants::Offer(said(&app).to_owned()));
    let response = shown_behind(&app, &about);
    answer(&mut app, about, Ok(response));
    assert_eq!(step(&app), Some(Step::Ways));
    let shown = now_shown(&mut app);
    assert!(shown.contains("Behind task 1"), "{shown}");
    assert!(shown.contains("Dropped task 1."), "{shown}");

    // If nothing waits, only the drop is told.
    let mut app = board_of(Scheme::Plain, SIZE, all.clone(), 6);
    act(&mut app, Action::Drop);
    let before = app.bottom.clone();
    answer_with_the_tasks(&mut app);
    assert_eq!(step(&app), None);
    assert_eq!(app.bottom, before);
    assert!(said(&app).starts_with("Dropped task 6."), "{}", said(&app));

    // After anything else, nothing is asked.
    let mut app = board_of(Scheme::Plain, SIZE, all, 5);
    act(&mut app, Action::Stop);
    let is_about_others = |ask: &Ask| matches!(ask.then, Then::Behind(_));
    assert!(!app.asks.iter().any(is_about_others), "{:?}", app.asks);
}

#[test]
fn a_stuck_task_leads_to_the_one_that_was_given_up_and_that_one_to_itself() {
    for chosen in [2, 4] {
        for keys in ["B", ":behind\n"] {
            let mut app = board(chosen);
            type_keys(&mut app, keys);
            assert_eq!(asked(&mut app).1, asks_for(1), "{keys} on {chosen}");
        }
    }
    // The one that was given up is in the list of the closed tasks.
    for state in [TaskState::Dropped, TaskState::Cleaned] {
        let mut all = tasks();
        all[0].state = state;
        let mut app = board_of(Scheme::Plain, SIZE, all, 2);
        type_keys(&mut app, "v");
        choose_closed(&mut app, 1);
        type_keys(&mut app, "B");
        let (about, request) = asked(&mut app);
        assert_eq!(request, asks_for(1), "{state}");
        let response = shown_behind(&app, &about);
        answer(&mut app, about, Ok(response));
        assert_eq!(step(&app), Some(Step::Ways), "{state}");
    }
    // In the details of a task too.
    let mut app = board(3);
    app.open_details();
    app.asks.clear();
    type_keys(&mut app, "B");
    answer_with_the_tasks(&mut app);
    assert_eq!(step(&app), Some(Step::Ways));

    let mut app = board_of(Scheme::Plain, SIZE, Vec::new(), 1);
    type_keys(&mut app, "B");
    assert!(app.asks.is_empty());
    let none = "There is no task here.";
    assert_eq!(app.bottom, Bottom::Wrong(none.to_owned()));
}

#[test]
fn a_task_that_none_waits_for_says_so() {
    let none = |text: &str| Bottom::Message(text.to_owned());
    let mut app = board_of(Scheme::Plain, SIZE, many_behind(0), 1);
    type_keys(&mut app, "v");
    choose_closed(&mut app, 1);
    type_keys(&mut app, "B");
    answer_with_the_tasks(&mut app);
    assert_eq!(step(&app), None);
    assert_eq!(app.bottom, none("No task waits for task 1."));

    // What waits for this one can still go on, so the daemon is not asked.
    let mut app = board(5);
    type_keys(&mut app, "B");
    assert!(app.asks.is_empty());
    let why = "Task 5 was not dropped or cleaned, and does not wait for such a task.";
    assert_eq!(app.bottom, none(why));
}

#[test]
fn the_command_takes_no_text_and_is_only_for_the_task_that_was_chosen_with_it() {
    let mut app = board(2);
    type_keys(&mut app, ":behind 3\n");
    assert!(app.asks.is_empty());
    let why = "Not a command: behind 3";
    assert_eq!(app.bottom, Bottom::Wrong(why.to_owned()));

    type_keys(&mut app, ":behind");
    app.spaces.shown_mut().select(id(5));
    type_keys(&mut app, "\n");
    assert!(app.asks.is_empty());
    let why = "Another task was chosen meanwhile. Nothing happened. Type :behind again.";
    assert_eq!(app.bottom, Bottom::Wrong(why.to_owned()));
}

#[test]
fn a_daemon_of_another_version_is_not_asked() {
    let mut app = board(2);
    app.spaces.shown_mut().link = Link::OtherVersion;
    type_keys(&mut app, "B");
    assert!(app.asks.is_empty());
    assert!(matches!(app.bottom, Bottom::Wrong(_)), "{:?}", app.bottom);

    let mut app = dialog(&[]);
    app.spaces.shown_mut().link = Link::OtherVersion;
    type_keys(&mut app, "x");
    assert!(app.asks.is_empty());
    let form = app.behind.as_ref().unwrap();
    assert!(form.error.is_some() && !form.sending);
}

#[test]
fn if_the_tasks_cannot_be_read_it_is_told_and_no_dialog_opens() {
    let wrong = |why: &str| {
        let what = format!("The tasks behind task 1 are not known: {why}");
        Bottom::Wrong(what)
    };
    let mut app = board(2);
    type_keys(&mut app, "B");
    let (about, _) = asked(&mut app);
    answer(&mut app, about.clone(), Err("no\ndaemon"));
    assert_eq!(step(&app), None);
    let Bottom::Wrong(told) = &app.bottom else {
        panic!("{:?}", app.bottom);
    };
    assert!(told.starts_with("The tasks behind task 1 are not known: no"));
    assert!(!told.contains('\n'), "{told}");

    answer(&mut app, about, Ok(Response::RefreshRequested));
    let why = Got::Response(Response::RefreshRequested).unexpected();
    assert_eq!(app.bottom, wrong(&why));
}

/// What is said while the dialog cannot open.
const STILL: &str = "Still behind task 1: tasks 2, 3, 4. B on one of them helps.";

/// The offer that follows the drop of the task 1.
fn offer() -> Wants {
    Wants::Offer("Dropped task 1.".to_owned())
}

#[test]
fn the_daemon_is_not_asked_again_about_the_same_tasks_before_it_answers() {
    // Twice by the user, or by the user while the offer after a drop is asked for.
    let by_the_user: Doing = |app| type_keys(app, "B");
    let after_a_drop: Doing = |app| app.ask_behind(name("app"), id(1), offer());
    for first in [by_the_user, after_a_drop] {
        let mut app = board(2);
        first(&mut app);
        type_keys(&mut app, "B");
        assert_eq!(app.asks.len(), 1);
        answer_with_the_tasks(&mut app);
        now_shown(&mut app);
        // Neither does an offer that comes once the dialog is there.
        after_a_drop(&mut app);
        assert!(app.asks.is_empty());
        type_keys(&mut app, "x");
        let (about, _) = asked(&mut app);
        answer(&mut app, about, Ok(changed_tasks(&[2, 3])));
        assert_eq!(said(&app), "Took task 1 away from tasks 2, 3.");
        assert_eq!(app.later, None, "nothing else is said after that");
        type_keys(&mut app, "B");
        assert_eq!(app.asks.len(), 1, "it was answered");

        // Who asked is told that there is none.
        let mut app = board(2);
        first(&mut app);
        type_keys(&mut app, "B");
        let (about, _) = asked(&mut app);
        let none = Response::Behind {
            behind: Behind::default(),
            titles: Vec::new(),
        };
        answer(&mut app, about, Ok(none));
        assert_eq!(said(&app), "No task waits for task 1.");
    }

    // Nor while the way that was chosen is on its way.
    let mut app = dialog(&["x"]);
    press(&mut app, KeyCode::Esc);
    let (about, _) = asked(&mut app);
    type_keys(&mut app, "B");
    assert!(app.asks.is_empty());
    answer(&mut app, about, Ok(changed_tasks(&[2, 3])));
    assert_eq!(said(&app), "Took task 1 away from tasks 2, 3.");

    // The tasks behind another one are something else.
    let mut app = dialog(&[]);
    app.ask_behind(name("app"), id(8), offer());
    assert_eq!(asked(&mut app).1, asks_for(8));
}

#[test]
fn an_offer_does_not_come_between_a_user_and_what_they_do_by_then() {
    // The list of keys, the help, the usage, the list of projects, a dialog, and a field. What
    // is said waits until one of the last two is closed.
    for (keys, waits) in [
        (" ", false),
        ("?", false),
        ("u", false),
        ("\u{10}", false),
        ("n", true),
        ("/log", true),
    ] {
        let mut app = board(2);
        type_keys(&mut app, "B");
        let (about, _) = asked(&mut app);
        type_keys(&mut app, keys);
        let response = shown_behind(&app, &about);
        answer(&mut app, about, Ok(response));
        assert_eq!(step(&app), None, "{keys}");
        assert_eq!(said(&app) == STILL, !waits, "{keys}");
        if waits {
            press(&mut app, KeyCode::Esc);
            assert_eq!(said(&app), STILL, "{keys}");
        }
    }

    // The question for the name of a new account, and the sign-in to it. The next key is for
    // them.
    for keys in ["uj\n", "uj\nprivate\n"] {
        let mut app = board(2);
        (app.usage, app.accounts) = (Some(usage_with_work()), with_work(work()));
        app.ask_behind(name("app"), id(1), offer());
        let (about, _) = asked(&mut app);
        type_keys(&mut app, keys);
        let signs_in = app.sign_in.is_some();
        assert_eq!(app.account_dialog.question.is_some(), !signs_in, "{keys}");
        if signs_in {
            sign_in_says(&mut app, SIZE, "Paste code here > ");
            app.to_sign_in.clear();
        }
        app.asks.clear();
        let response = shown_behind(&app, &about);
        answer(&mut app, about, Ok(response));

        assert_eq!(step(&app), None, "{keys}");
        assert_eq!(said(&app), format!("Dropped task 1. {STILL}"));
        now_shown(&mut app);
        type_keys(&mut app, "x");
        assert!(app.asks.is_empty() && app.shows_usage, "{keys}");
        if signs_in {
            let typed = &app.to_sign_in[..];
            assert!(
                matches!(typed, [Command::Type(bytes)] if bytes == b"x"),
                "{typed:?}"
            );
        } else {
            assert_shows(&mut app, "x");
            let question = format!("{:?}", app.account_dialog.question);
            assert!(question.contains('x'), "{question}");
        }
    }
}

#[test]
fn what_was_said_about_the_drop_is_not_lost_if_the_dialog_does_not_open() {
    let dropped = "Dropped task 1. But the teardown exited with code 1, see its log.";
    let offer = || AboutBehind {
        project: name("app"),
        id: id(1),
        wants: Wants::Offer(dropped.to_owned()),
    };
    // The user began something else before either of the two answers came.
    let mut app = board(5);
    type_keys(&mut app, "n");
    app.tell(Bottom::Message(dropped.to_owned()));
    let response = shown_behind(&app, &offer());
    answer(&mut app, offer(), Ok(response));
    press(&mut app, KeyCode::Esc);
    assert_eq!(said(&app), format!("{dropped} {STILL}"));

    let mut app = board(5);
    app.tell(Bottom::Message(dropped.to_owned()));
    answer(&mut app, offer(), Err("no daemon"));
    let what = format!("{dropped} The tasks behind task 1 are not known: no daemon");
    assert_eq!(app.bottom, Bottom::Wrong(what));
}

/// The projects `api` and `web`, each with [`tasks`], in one group and beside it `docs`.
fn projects() -> App {
    let all = ["api", "web", "docs"].map(|name| (name, name, tasks()));
    let mut app = projects_app(Scheme::Plain, &all);
    tell_groups(&mut app, &[("shop", "shop", &["api", "web"])]);
    app
}

#[test]
fn the_dialog_names_its_project_on_the_board_of_a_group_and_not_the_chosen_one() {
    let mut app = projects();
    app.show_entry(&group("shop"));
    app.give_the_board_the_keys();
    app.choose(card_in(&app, "api", 2));
    now_shown(&mut app);
    app.asks.clear();
    type_keys(&mut app, "B");
    let (about, _) = asked(&mut app);
    assert_eq!(about.project, name("api"));
    app.choose(card_in(&app, "web", 5));
    let response = shown_behind(&app, &about);
    answer(&mut app, about, Ok(response));
    assert_shows(&mut app, "Behind task 1 · api");
    assert_eq!(app.spaces.shown().project, name("api"));

    type_keys(&mut app, "x");
    let (about, request) = asked(&mut app);
    assert!(
        matches!(&request, Request::PlanBehind { project, .. } if *project == name("api")),
        "{request:?}"
    );
    answer(&mut app, about, Ok(changed_tasks(&[2, 3])));
    assert_eq!(said(&app), "api: Took task 1 away from tasks 2, 3.");
}

#[test]
fn the_dialog_does_not_open_over_the_board_of_another_project() {
    let mut app = projects();
    app.show(&name("api"));
    app.give_the_board_the_keys();
    app.spaces.shown_mut().select(id(2));
    app.asks.clear();
    type_keys(&mut app, "B");
    let (about, _) = asked(&mut app);
    app.show(&name("docs"));
    let response = shown_behind(&app, &about);
    answer(&mut app, about, Ok(response));
    assert_eq!(step(&app), None);
    assert_eq!(said(&app), format!("api: {STILL}"));

    // Nor over a task of another project that is open on the board of the group, or over its
    // conversation.
    for (open, opens) in [("web", false), ("api", true)] {
        for talks in [false, true] {
            let mut app = projects();
            app.show_entry(&group("shop"));
            app.give_the_board_the_keys();
            app.choose(card_in(&app, open, 5));
            now_shown(&mut app);
            if talks {
                let mut task = titled(5, "Add a login page", TaskState::Running);
                task.interactive = true;
                put(&mut app, task);
                app.talk_to_current();
            } else {
                type_keys(&mut app, "\n");
            }
            app.asks.clear();
            app.ask_behind(name("api"), id(1), Wants::Show);
            answer_with_the_tasks(&mut app);
            assert_eq!(step(&app).is_some(), opens, "{open} {talks}");
            assert!(app.details.is_some(), "{open} {talks}");
            assert_eq!(app.talk.is_some(), talks, "{open}");
            assert_eq!(app.spaces.shown().project, name(open));
        }
    }
}

/// The dialog about the project `api` on the board of its group, or on its own board.
fn dialog_about_api(in_the_group: bool) -> App {
    let mut app = projects();
    if in_the_group {
        app.show_entry(&group("shop"));
    } else {
        app.show(&name("api"));
    }
    app.give_the_board_the_keys();
    app.choose(card_in(&app, "api", 2));
    now_shown(&mut app);
    app.asks.clear();
    type_keys(&mut app, "B");
    answer_with_the_tasks(&mut app);
    assert_shows(&mut app, "Behind task 1");
    app
}

#[test]
fn the_dialog_goes_with_its_project() {
    // Another client removes it.
    for in_the_group in [false, true] {
        let mut app = dialog_about_api(in_the_group);
        tell_projects(&mut app, &["web", "docs"], &[("shop", "shop", &["web"])]);
        assert_eq!(step(&app), None, "{in_the_group}");
        type_keys(&mut app, "x");
        assert!(
            app.asks
                .iter()
                .all(|ask| !matches!(ask.then, Then::Behind(_)))
        );
    }
    // Another client takes it out of the group whose board is shown.
    let mut app = dialog_about_api(true);
    tell_groups(&mut app, &[("shop", "shop", &["web"])]);
    assert_eq!(app.spaces.shown().project, name("api"));
    assert!(app.spaces.shown_group().is_none());
    assert_shows(&mut app, "Behind task 1");
    type_keys(&mut app, "x");
    assert_eq!(asked(&mut app).0.project, name("api"));
}

#[test]
fn in_a_conversation_the_dialog_opens_but_not_while_the_user_types_to_the_agent() {
    let mut all = tasks();
    all[1].interactive = true;
    all[4].interactive = true;
    // Task 2 is stuck, and its conversation is open before it starts.
    for keys in [" B", "B", ":behind\n"] {
        let mut app = board_of(Scheme::Plain, SIZE, all.clone(), 2);
        app.talk_to_current();
        if keys == " B" {
            type_keys(&mut app, " ");
            assert_shows(&mut app, "plan what is stuck");
            type_keys(&mut app, "B");
        } else {
            type_keys(&mut app, keys);
        }
        answer_with_the_tasks(&mut app);
        assert!(app.talk.is_some(), "{keys}");
        assert_shows(&mut app, "Behind task 1");
        type_keys(&mut app, "x");
        assert_eq!(asked(&mut app).1, takes(Way::DoNotWait), "{keys}");
    }

    // The agent of task 5 runs, and what is typed goes to it.
    for types in [true, false] {
        let mut app = board_of(Scheme::Plain, SIZE, all.clone(), 2);
        type_keys(&mut app, "B");
        let (about, _) = asked(&mut app);
        talk_to(&mut app, 5, SIZE, b"ready");
        if !types {
            press(&mut app, control('g'));
        }
        app.to_session.clear();
        let response = shown_behind(&app, &about);
        answer(&mut app, about, Ok(response));
        assert_eq!(step(&app).is_none(), types);
        assert_eq!(said(&app) == STILL, types, "{}", said(&app));
        type_keys(&mut app, "x");
        let typed = &app.to_session[..];
        let is_typed = matches!(typed, [Command::Type(bytes)] if bytes == b"x");
        assert_eq!(is_typed, types, "{typed:?}");
    }
}

#[test]
fn each_way_is_sent_with_the_tasks_that_were_shown_and_told_once_it_is_taken() {
    for (steps, way, changed, told) in [
        (
            &["x"][..],
            Way::DoNotWait,
            &[2, 3][..],
            "Took task 1 away from tasks 2, 3.",
        ),
        (
            &["w", "\n"],
            Way::WaitFor(id(7)),
            &[2, 3],
            "Made tasks 2, 3 wait for task 7.",
        ),
        (
            &["D", "\n"],
            Way::DropAll,
            &[2, 3, 4],
            "Dropped tasks 2, 3, 4. v shows the closed tasks.",
        ),
    ] {
        let mut app = dialog(steps);
        assert_shows(&mut app, "Asking the daemon");
        let (about, request) = asked(&mut app);
        assert_eq!(request, takes(way));
        assert!(app.asks.is_empty());
        answer(&mut app, about, Ok(changed_tasks(changed)));
        assert_eq!(step(&app), None, "{way:?}");
        assert_eq!(app.bottom, Bottom::done(told), "{way:?}");
    }
}

#[test]
fn if_other_tasks_wait_by_then_they_are_shown_anew_and_the_next_answer_is_about_them() {
    let why = "Nothing was changed, because other tasks wait now.";
    let mut app = dialog(&["D", "j", "\n"]);
    let (about, _) = asked(&mut app);
    // Another client added a task, and task 3 does not wait anymore.
    put(&mut app, titled(3, "Measure", TaskState::Queued));
    put(
        &mut app,
        waiting(9, "Release the new parser", (1, TaskState::Dropped)),
    );
    let now = shown_behind(&app, &about);
    answer(&mut app, about, Ok(now));
    let form = app.behind.as_ref().unwrap();
    assert_eq!(
        (form.step, form.first, form.sending),
        (Step::Ways, 0, false)
    );
    // What the user did not see yet cannot be confirmed.
    type_keys(&mut app, "x");
    assert!(app.asks.is_empty());
    assert_shows(&mut app, why);
    assert_shows(&mut app, "Release the new parser");
    type_keys(&mut app, "x");
    let Request::PlanBehind { seen, .. } = asked(&mut app).1 else {
        panic!("something else was asked");
    };
    let expected = Behind {
        direct: vec![id(2), id(9)],
        through: vec![id(4)],
    };
    assert_eq!(seen, Some(expected));
}

#[test]
fn if_other_tasks_wait_by_then_and_there_is_nothing_to_show_it_is_told() {
    let why = Bottom::Wrong("Nothing was changed, because other tasks wait now.".to_owned());
    // The user closed the dialog meanwhile.
    let mut app = dialog(&["x"]);
    press(&mut app, KeyCode::Esc);
    let (about, _) = asked(&mut app);
    let response = shown_behind(&app, &about);
    answer(&mut app, about, Ok(response));
    assert_eq!((step(&app), &app.bottom), (None, &why));
    // No task waits anymore.
    let mut app = dialog(&["x"]);
    let (about, _) = asked(&mut app);
    let none = Response::Behind {
        behind: Behind::default(),
        titles: Vec::new(),
    };
    answer(&mut app, about, Ok(none));
    assert_eq!((step(&app), &app.bottom), (None, &why));
}

#[test]
fn a_refusal_is_said_in_the_dialog_or_at_the_bottom_if_it_was_closed() {
    let mut app = dialog(&["w", "\n"]);
    let (about, _) = asked(&mut app);
    let why = "task 7 is merged; only an open task can be waited for";
    answer(&mut app, about, Err(why));
    let form = app.behind.as_ref().unwrap();
    assert_eq!((form.step, form.sending), (Step::Other, false));
    let said_there = "Task 7 is merged; only an open task can be waited for";
    assert_eq!(form.error.as_deref(), Some(said_there));
    assert_shows(&mut app, "Task 7 is merged");
    // It is about what was chosen, so it goes when something else is looked for.
    type_keys(&mut app, "l");
    assert_eq!(app.behind.as_ref().unwrap().error, None);
    // The user can try again.
    now_shown(&mut app);
    press(&mut app, KeyCode::Enter);
    let (about, request) = asked(&mut app);
    assert_eq!(request, takes(Way::WaitFor(id(7))));

    // While the same is tried again, the old error is gone.
    answer(&mut app, about, Err(why));
    press(&mut app, KeyCode::Enter);
    let form = app.behind.as_ref().unwrap();
    assert_eq!((&form.error, form.sending), (&None, true));
    let (about, _) = asked(&mut app);

    // It is not said about another way.
    answer(&mut app, about.clone(), Err(why));
    press(&mut app, KeyCode::Esc);
    assert_eq!(app.behind.as_ref().unwrap().error, None);
    press(&mut app, KeyCode::Esc);
    answer(&mut app, about, Err(why));
    assert_eq!(step(&app), None);
    let told = format!("About the tasks behind task 1: {why}");
    assert_eq!(app.bottom, Bottom::Wrong(told));
}

#[test]
fn an_answer_is_never_for_a_dialog_that_was_opened_later() {
    // The second one is about the task 6, which was dropped too.
    let mut app = dialog(&["x"]);
    let (first, _) = asked(&mut app);
    press(&mut app, KeyCode::Esc);
    put(&mut app, titled(6, "Log requests", TaskState::Dropped));
    put(&mut app, stuck_behind(9, 6));
    app.ask_behind(name("app"), id(6), offer());
    answer_with_the_tasks(&mut app);
    answer(&mut app, first, Err("no"));
    let form = app.behind.as_ref().expect("the second one stays open");
    assert_eq!((form.id, &form.error), (id(6), &None));
}

#[test]
fn an_answer_of_another_kind_is_an_error_in_the_dialog() {
    let mut app = dialog(&["x"]);
    let (about, _) = asked(&mut app);
    answer(&mut app, about, Ok(Response::RefreshRequested));
    let form = app.behind.as_ref().unwrap();
    assert!(form.error.is_some() && !form.sending);
}

#[test]
fn nothing_is_sent_that_was_not_drawn_or_while_an_answer_is_awaited() {
    let mut app = board(2);
    type_keys(&mut app, "B");
    answer_with_the_tasks(&mut app);
    type_keys(&mut app, "x");
    assert!(app.asks.is_empty(), "the dialog was not drawn");
    now_shown(&mut app);
    type_keys(&mut app, "D\n");
    assert!(app.asks.is_empty(), "the question was not drawn");
    now_shown(&mut app);
    press(&mut app, KeyCode::Esc);
    now_shown(&mut app);
    type_keys(&mut app, "w\n");
    assert!(app.asks.is_empty(), "the other tasks were not drawn");

    for steps in [&["x"][..], &["w", "\n"], &["D", "\n"]] {
        let mut app = dialog(steps);
        assert_eq!(app.asks.len(), 1);
        let before = step(&app);
        for keys in ["x", "w", "D", "\n"] {
            type_keys(&mut app, keys);
            now_shown(&mut app);
        }
        app.event(Event::Paste("login".to_owned()));
        assert_eq!((app.asks.len(), step(&app)), (1, before), "{steps:?}");
        assert_eq!(app.behind.as_ref().unwrap().find.text(), "", "{steps:?}");
    }
}

#[test]
fn a_window_without_room_for_the_dialog_takes_no_way() {
    for size in [(29, 24), (80, 12)] {
        let mut app = dialog(&[]);
        let small = screen(&mut app, size);
        assert!(!small.contains("wait for"), "{small}");
        type_keys(&mut app, "x");
        assert!(app.asks.is_empty(), "{size:?}");
        now_shown(&mut app);
        type_keys(&mut app, "x");
        assert_eq!(asked(&mut app).1, takes(Way::DoNotWait));
    }
}

#[test]
fn a_key_with_ctrl_is_no_way_and_a_full_width_one_is() {
    let mut app = dialog(&[]);
    for letter in ['x', 'w', 'D'] {
        press(&mut app, control(letter));
        assert!(app.asks.is_empty(), "{letter}");
        assert_eq!(step(&app), Some(Step::Ways), "{letter}");
    }
    // Some terminals tell that shift is held for a capital letter.
    let mut shifted = dialog(&[]);
    let capital = KeyEvent::new(KeyCode::Char('D'), KeyModifiers::SHIFT);
    press(&mut shifted, capital);
    assert_eq!(step(&shifted), Some(Step::DropAll));

    type_keys(&mut app, "ｘ");
    assert_eq!(asked(&mut app).1, takes(Way::DoNotWait));

    // In the field it is what the user typed.
    let app = dialog(&["w", "ｘ"]);
    assert_eq!(app.behind.as_ref().unwrap().find.text(), "ｘ");
}

/// The tasks that those behind the task 1 can wait for instead.
fn offered(app: &App) -> Vec<TaskId> {
    let form = app.behind.as_ref().unwrap();
    let tasks = app.others_to_wait_for(form).into_iter();
    tasks.map(|task| task.id).collect()
}

/// The way that `enter` sends.
#[track_caller]
fn confirmed(app: &mut App) -> Way {
    press(app, KeyCode::Enter);
    match asked(app).1 {
        Request::PlanBehind { way: Some(way), .. } => way,
        other => panic!("{other:?}"),
    }
}

#[test]
fn only_an_open_task_that_is_not_behind_them_can_be_waited_for() {
    let mut app = dialog(&["w"]);
    assert_eq!(offered(&app), [id(7), id(6), id(5)]);
    for (find, found) in [("LOGIN", 5), ("needs", 6), ("7", 7)] {
        let mut app = dialog(&["w", find]);
        assert_eq!(offered(&app), [id(found)], "{find}");
        assert_eq!(confirmed(&mut app), Way::WaitFor(id(found)), "{find}");
    }
    app.event(Event::Paste("login".to_owned()));
    assert_eq!(offered(&app), [id(5)]);
    press(&mut app, KeyCode::Enter);
    assert!(app.asks.is_empty(), "the task that matches was not drawn");
    now_shown(&mut app);
    assert_eq!(confirmed(&mut app), Way::WaitFor(id(5)));

    let mut app = dialog(&["w", "zzz"]);
    assert_shows(
        &mut app,
        "No open task matches. One that is stuck is not listed.",
    );
    press(&mut app, KeyCode::Enter);
    assert!(app.asks.is_empty());

    // Nor one that is stuck behind another task, because what waits for it is stuck too.
    let mut app = dialog(&["w"]);
    put(&mut app, titled(6, "Log requests", TaskState::Dropped));
    put(&mut app, stuck_behind(9, 6));
    assert_eq!(offered(&app), [id(7), id(5)]);

    // Only the list has a field.
    let mut app = dialog(&[]);
    app.event(Event::Paste("login".to_owned()));
    assert_eq!(app.behind.as_ref().unwrap().find.text(), "");
}

#[test]
fn a_key_that_only_moves_the_cursor_in_the_field_keeps_the_mark() {
    let mut app = dialog(&["w", "o"]);
    press(&mut app, KeyCode::Down);
    now_shown(&mut app);
    let marked = app.behind.as_ref().unwrap().at;
    assert_eq!(marked, Some(offered(&app)[1]));
    press(&mut app, KeyCode::Left);
    assert_eq!(app.behind.as_ref().unwrap().at, marked);
}

#[test]
fn the_mark_moves_with_the_arrows_and_the_wheel_and_stops_at_the_ends() {
    for (moves, marked) in [(1, 6), (2, 5), (3, 5), (4, 5)] {
        let mut keys = dialog(&["w"]);
        let mut wheel = dialog(&["w"]);
        for _ in 0..moves {
            press(&mut keys, KeyCode::Down);
            mouse(&mut wheel, MouseEventKind::ScrollDown, (40, 12));
        }
        for app in [&mut keys, &mut wheel] {
            now_shown(app);
            assert_eq!(app.behind.as_ref().unwrap().at, Some(id(marked)));
        }
        for _ in 0..moves {
            press(&mut keys, KeyCode::Up);
            mouse(&mut wheel, MouseEventKind::ScrollUp, (40, 12));
        }
        for app in [&mut keys, &mut wheel] {
            assert_eq!(confirmed(app), Way::WaitFor(id(7)));
        }
    }
}

#[test]
fn enter_is_for_the_task_that_was_drawn_as_marked_whatever_happened_since() {
    let mut app = dialog(&["w"]);
    // A newer task goes to the top of the list, and the mark stays where it is.
    put(&mut app, titled(9, "Newer", TaskState::Queued));
    assert_eq!(offered(&app)[0], id(9));
    assert_eq!(confirmed(&mut app), Way::WaitFor(id(7)));
    let mut app = dialog(&["w"]);
    put(&mut app, titled(9, "Newer", TaskState::Queued));
    now_shown(&mut app);
    assert_eq!(confirmed(&mut app), Way::WaitFor(id(7)));

    // The daemon says that this one is closed.
    let mut app = dialog(&["w"]);
    put(&mut app, titled(7, "Keep", TaskState::Merged));
    assert_eq!(confirmed(&mut app), Way::WaitFor(id(7)));
    let mut app = dialog(&["w"]);
    put(&mut app, titled(7, "Keep", TaskState::Merged));
    now_shown(&mut app);
    assert_eq!(confirmed(&mut app), Way::WaitFor(id(6)));
}

/// Clicks on the place on the screen that does `does`.
#[track_caller]
fn click_on(app: &mut App, does: &Does) {
    now_shown(app);
    let place = app.hits.places.iter().rev().find(|(_, it)| it == does);
    let area = place.expect("nothing there does that").0;
    click(app, (area.x, area.y));
}

#[test]
fn clicks_choose_the_way_and_the_other_task() {
    let mut app = dialog(&[]);
    click_on(&mut app, &Does::Key(KeyCode::Char('w').into()));
    click_on(&mut app, &Does::After(id(5)));
    now_shown(&mut app);
    click_on(&mut app, &Does::Key(KeyCode::Enter.into()));
    assert_eq!(asked(&mut app).1, takes(Way::WaitFor(id(5))));
    // While it is sent, the mark stays.
    click_on(&mut app, &Does::After(id(6)));
    assert_eq!(app.behind.as_ref().unwrap().at, Some(id(5)));
    mouse(&mut app, MouseEventKind::ScrollUp, (40, 12));
    assert_eq!(app.behind.as_ref().unwrap().at, Some(id(5)));
}

#[test]
fn a_task_that_cannot_be_chosen_does_not_look_like_a_place_to_click() {
    for (keys, can_be_chosen) in [(&[][..], false), (&["D"], false), (&["w"], true)] {
        let app = dialog(keys);
        let mut rows = app.hits.places.iter();
        let is_there = rows.any(|(_, does)| matches!(does, Does::After(_)));
        assert_eq!(is_there, can_be_chosen, "{keys:?}");
    }
}

#[test]
fn esc_and_a_click_beside_go_one_step_back_and_the_cross_closes() {
    let leaves: [Doing; 2] = [|app| press(app, KeyCode::Esc), |app| click(app, (0, 12))];
    for leave in leaves {
        for key in ["w", "D"] {
            let mut app = dialog(&[key]);
            leave(&mut app);
            assert_eq!(step(&app), Some(Step::Ways), "{key}");
            now_shown(&mut app);
            leave(&mut app);
            assert_eq!(step(&app), None, "{key}");
        }
        // The answer is told at the bottom.
        let mut app = dialog(&["D", "\n"]);
        leave(&mut app);
        assert_eq!(step(&app), None);
        assert_eq!(app.asks.len(), 1);
    }
    let mut app = dialog(&["w"]);
    click_on(&mut app, &Does::Close);
    assert_eq!(step(&app), None);
    // What was looked for is gone when the user comes back to the list.
    let mut app = dialog(&["w", "login", "\u{1b}", "w"]);
    assert_eq!(offered(&app).len(), 3);
    assert_eq!(confirmed(&mut app), Way::WaitFor(id(7)));
    // So is the mark, also if both keys come before the next drawing.
    let mut app = dialog(&["w"]);
    press(&mut app, KeyCode::Down);
    now_shown(&mut app);
    type_keys(&mut app, "\u{1b}w");
    now_shown(&mut app);
    assert_eq!(confirmed(&mut app), Way::WaitFor(id(7)));
}

#[test]
fn a_long_list_scrolls_and_says_how_much_is_out_of_view() {
    let mut app = opened(Scheme::Plain, SIZE, many_behind(12), &[]);
    let room = {
        let shown = now_shown(&mut app);
        shown.matches("Step number").count()
    };
    assert!((1..12).contains(&room), "{room}");
    let last = 12 - room;
    assert_shows(&mut app, &format!("↑ 0  ↓ {last} more"));
    let moves: [(Doing, usize); 6] = [
        (|app| type_keys(app, "j"), 1),
        (|app| press(app, KeyCode::Down), 2),
        (|app| type_keys(app, "k"), 1),
        (|app| press(app, KeyCode::Up), 0),
        (|app| type_keys(app, "k"), 0),
        (|app| mouse(app, MouseEventKind::ScrollDown, (40, 12)), 1),
    ];
    for (at, (go, first)) in moves.into_iter().enumerate() {
        go(&mut app);
        now_shown(&mut app);
        assert_eq!(app.behind.as_ref().unwrap().first, first, "{at}");
    }
    type_keys(&mut app, &"j".repeat(30));
    assert_shows(&mut app, &format!("↑ {last}  ↓ 0 more"));
    assert_shows(&mut app, "Step number 13");
    // In the question about all of them too, from its top.
    type_keys(&mut app, "D");
    assert_shows(&mut app, "Step number 2 ");
    press(&mut app, control('j'));
    assert_shows(&mut app, "Step number 2 ");
    type_keys(&mut app, "j");
    now_shown(&mut app);
    assert_eq!(app.behind.as_ref().unwrap().first, 1);
}

#[test]
fn the_list_of_keys_has_it_only_where_a_task_is_stuck() {
    let name = "plan what is stuck";
    let has_it = |app: &App| {
        let mut entries = app.sections().into_iter().flat_map(|it| it.entries);
        entries.any(|entry| entry.name == name)
    };
    for (chosen, expected) in [(2, true), (4, true), (5, false), (7, false)] {
        assert_eq!(has_it(&board(chosen)), expected, "{chosen}");
    }
    // A closed task has it as long as others wait for it. The others can go on.
    for (state, others_wait, expected) in [
        (TaskState::Dropped, true, true),
        (TaskState::Cleaned, true, true),
        (TaskState::Dropped, false, false),
        (TaskState::Merged, true, false),
    ] {
        let mut all = vec![titled(1, "Try another parser", state)];
        if others_wait {
            let on = titled(2, "Use the new parser", TaskState::Waiting);
            let after = vec![id(1)];
            all.push(Task { after, ..on });
        }
        let mut app = board_of(Scheme::Plain, SIZE, all, 1);
        type_keys(&mut app, "v");
        choose_closed(&mut app, 1);
        assert_eq!(has_it(&app), expected, "{state} {others_wait}");
    }
    let mut app = board(2);
    type_keys(&mut app, " ");
    assert_shows(&mut app, name);
}
