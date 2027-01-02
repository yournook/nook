use nook_protocol::open_terminal::{OpenTerminals, TerminalOf};
use nook_protocol::protocol::{ErrorCode, Snapshot};
use nook_protocol::task::{Task, TaskState};

use super::*;
use crate::app::Update as Daemon;

fn of_task() -> App {
    let mut app = shop_board(Scheme::Plain, SIZE);
    type_in_shell(&mut app, shell_of("app", Some(18)), SIZE, "$ ");
    app.asks.clear();
    app
}

fn hear(app: &mut App, says: Response) {
    let number = app.spaces.by_project(&name("app")).unwrap().number;
    app.daemon(number, Daemon::Message(says));
}

/// The daemon says what the task of `app` is now.
fn tell(app: &mut App, change: impl FnOnce(&mut Task)) {
    let space = app.spaces.by_project(&name("app")).unwrap();
    let mut tasks: Vec<_> = space.live.tasks().cloned().collect();
    change(tasks.iter_mut().find(|task| task.id == id(18)).unwrap());
    let snapshot = Snapshot { seq: 2, tasks };
    hear(app, Response::Snapshot(snapshot));
}

fn requests(app: &mut App) -> Vec<Request> {
    lead_asks(app).into_iter().map(|(_, it)| it).collect()
}

fn terminal_of(task: Option<u64>) -> TerminalOf {
    shell_of("app", task).of()
}

#[test]
fn two_keys_on_the_board_open_that_of_the_task_or_of_the_clone() {
    for (keys, task) in [("!t", Some(18)), ("!p", None)] {
        let mut app = shop_board(Scheme::Plain, SIZE);
        app.asks.clear();
        type_keys(&mut app, keys);
        let of = terminal_of(task);
        assert_eq!(
            requests(&mut app),
            [Request::OpenTerminal { of, device: None }]
        );
        let screen = shown(&mut app);
        assert!(screen.contains("The terminal opens…"), "{screen}");
    }
}

#[test]
fn what_is_typed_goes_to_the_shell_until_ctrl_g() {
    let mut app = of_task();
    for char in "cdq!".chars() {
        app.console_event(&Event::Key(KeyCode::Char(char).into()));
    }
    assert_eq!(typed(&mut app), b"cdq!");
    app.console_event(&Event::Key(control('g')));
    press(&mut app, KeyCode::Char('q'));
    assert!(app.console.is_none());
    assert!(requests(&mut app).is_empty(), "the shell goes on");
    let says = "The terminal of task 18 is still open. ! t goes back to it.";
    assert_eq!(said(&app), says);
}

#[test]
fn only_its_own_key_closes_it() {
    let mut app = of_task();
    app.console_event(&Event::Key(control('g')));
    press(&mut app, KeyCode::Char('c'));
    assert_eq!(requests(&mut app), []);
    press(&mut app, KeyCode::Char('f'));
    let of = terminal_of(Some(18));
    let asked: Vec<_> = app.asks.iter().map(request).collect();
    assert_eq!(asked, [Request::CloseTerminal { of }]);
    let closed = Response::TerminalClosed { was_open: true };
    answer_lead(&mut app, Asked::End, Ok(closed));
    assert!(app.console.is_none());
    assert_eq!(said(&app), "The terminal of task 18 is closed.");
}

#[test]
fn the_window_closes_with_its_shell() {
    let mut app = of_task();
    tell_lead(&mut app, ended());
    assert!(app.console.is_none());
    assert_eq!(said(&app), "The terminal of task 18 is closed.");
    // Who typed `exit` and goes on means no task.
    app.asks.clear();
    for char in "ad".chars() {
        press(&mut app, KeyCode::Char(char));
    }
    assert!(app.asks.is_empty() && app.form.is_none());
}

#[test]
fn what_else_ends_the_window_is_said() {
    let mut app = of_task();
    let why = "could not read the recording";
    tell_lead(
        &mut app,
        What::Message(Response::error(ErrorCode::RequestFailed, why)),
    );
    assert!(app.console.is_none());
    assert_eq!(said(&app), why);
}

/// Its daemon knows no such terminal after it came back, so to open one would begin a new shell.
#[test]
fn one_that_ended_while_there_was_no_way_to_it_is_not_opened_again() {
    for is_there in [true, false] {
        let mut app = of_task();
        app.console_event(&Event::Key(control('g')));
        tell_lead(&mut app, lost());
        assert!(
            said(&app).contains("No way to the terminal"),
            "{}",
            said(&app)
        );
        has_daemon(&mut app, "app", Link::Live);
        app.clock += AGAIN_AFTER;
        app.settle_console();
        let tasks = is_there.then(|| id(18)).into_iter().collect();
        let open = OpenTerminals {
            clone: false,
            tasks,
        };
        hear(&mut app, Response::OpenTerminals(open));
        tell_lead(&mut app, lost());
        assert_eq!(app.console.is_some(), is_there);
        assert_eq!(requests(&mut app), []);
    }
}

#[test]
fn it_says_that_the_agent_works_there_too_only_while_it_does() {
    for (state, says) in [(TaskState::Running, true), (TaskState::NeedsReview, false)] {
        let mut app = of_task();
        tell(&mut app, |task| task.state = state);
        let screen = in_one_line(&shown(&mut app));
        let is_said = screen.contains("The agent works here too.");
        assert_eq!(is_said, says, "{screen}");
    }
}

#[test]
fn the_list_of_projects_opens_that_of_the_clone_and_marks_an_open_one() {
    let mut app = grouped(Scheme::Plain);
    app.show(&name("app"));
    press(&mut app, control('p'));
    let marks = |app: &mut App| shown(app).matches('>').count();
    let before = marks(&mut app);
    let open = OpenTerminals {
        clone: true,
        tasks: Vec::new(),
    };
    hear(&mut app, Response::OpenTerminals(open));
    assert_eq!(marks(&mut app), before + 1);
    app.asks.clear();
    press(&mut app, KeyCode::Char('!'));
    let of = terminal_of(None);
    assert_eq!(
        requests(&mut app),
        [Request::OpenTerminal { of, device: None }]
    );

    let mut app = shop_board(Scheme::Plain, SIZE);
    app.asks.clear();
    press(&mut app, control('p'));
    press(&mut app, KeyCode::Char('!'));
    assert!(requests(&mut app).is_empty(), "a group has no clone");
    assert!(
        said(&app).starts_with("Choose one project"),
        "{}",
        said(&app)
    );
}

#[test]
fn what_keeps_it_from_opening_is_said() {
    let mut app = shop_board(Scheme::Plain, SIZE);
    app.asks.clear();
    type_keys(&mut app, "!t");
    let why = "Task 18 has no worktree anymore.";
    answer_lead(&mut app, Asked::Start, Err(why));
    assert!(app.console.is_none());
    assert_eq!(said(&app), why);
}

#[test]
fn a_task_without_a_worktree_says_so_without_a_question_to_the_daemon() {
    let mut app = shop_board(Scheme::Plain, SIZE);
    tell(&mut app, |task| task.state = TaskState::Queued);
    app.asks.clear();
    type_keys(&mut app, "!t");
    assert_eq!(requests(&mut app), []);
    let says = "Task 18 has no worktree yet. Open the terminal once its agent has started.";
    assert_eq!(said(&app), says);
}
