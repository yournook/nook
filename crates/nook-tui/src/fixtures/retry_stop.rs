//! A project whose automatic retries are stopped: at the top of its board, in the list of
//! projects, in the dialog that allows them again, and on the tasks that would be retried.

use nook_core::hold::Hold;
use nook_core::prompt::Expected;
use nook_core::protocol::{Request, Response};
use nook_core::retry_stop::RetryStop;
use nook_core::stop::{Stop, StoppedBy};
use nook_core::task::{Task, TaskState};
use ratatui::crossterm::event::KeyCode;

use super::*;
use crate::app::{App, Bottom, Update};
use crate::asker::Work;
use crate::fixtures::answers::Asked;
use crate::project_form::Change;
use crate::theme::Scheme;

/// The stop after which task `number` was the last one that failed, a minute ago.
pub(crate) fn retry_stop(number: u64) -> RetryStop {
    RetryStop {
        task: id(number),
        at: now() - Duration::from_mins(1),
    }
}

/// Tells `app` whether the automatic retries of the project with the number `number` are stopped.
pub(crate) fn tell_retry_stop(app: &mut App, number: u64, stop: Option<RetryStop>) {
    app.daemon(number, Update::Message(Response::RetryStop { stop }));
}

/// Stops the project with the number `number` itself, or starts it.
fn tell_stop(app: &mut App, number: u64, is_stopped: bool) {
    let stop = is_stopped.then(|| Stop {
        by: StoppedBy::User,
        reason: Some("the disk is full".to_owned()),
        at: now(),
    });
    app.daemon(number, Update::Message(Response::ProjectStop { stop }));
}

/// The task 1, whose automatic retry waits in the queue.
fn queued_retry() -> Task {
    let failed = failed_with_retries(1, None);
    let mut retries = serde_json::to_value(&failed.retries).unwrap();
    retries["began_last"] = true.into();
    retries["stop"]["failure"] = serde_json::Value::Null;
    Task {
        state: TaskState::Queued,
        reason: "automatic retry 1 of 2".to_owned(),
        prompt: waits_for_retry().prompt,
        retries: serde_json::from_value(retries).unwrap(),
        ..failed
    }
}

/// The board with `overview` as the task 1 of a project whose retries are stopped, after `keys`.
fn held(scheme: Scheme, size: (u16, u16), overview: Task, keys: &str) -> App {
    let mut app = with_text(scheme, size, overview, "");
    tell_retry_stop(&mut app, 1, Some(retry_stop(1)));
    type_keys(&mut app, keys);
    app
}

/// The same with the task open.
fn held_and_open(scheme: Scheme, size: (u16, u16), overview: &Task) -> App {
    let mut app = held(scheme, size, overview.clone(), "");
    open(&mut app, results(overview), &named);
    app
}

/// The projects of the design, of which `app` has its retries stopped, `api` is stopped itself,
/// and `docs` is both.
fn stopped(scheme: Scheme) -> App {
    stop_some(managing(scheme))
}

fn stop_some(mut app: App) -> App {
    tell_retry_stop(&mut app, 1, Some(retry_stop(23)));
    tell_stop(&mut app, 2, true);
    tell_retry_stop(&mut app, 4, Some(retry_stop(7)));
    tell_stop(&mut app, 4, true);
    app
}

/// The board, the list, and the dialog of a project whose retries are stopped, and of one that is
/// stopped too. After that, the same in a group, and the tasks whose retries are held back.
pub(crate) fn retry_stop_screens(scheme: Scheme, size: (u16, u16)) -> Vec<(&'static str, App)> {
    let after = |keys| {
        let mut app = stopped(scheme);
        render(&mut app, size.0, size.1);
        press_keys(&mut app, keys);
        app
    };
    let in_a_group = |keys| {
        let mut app = stop_some(shop_board(scheme, size));
        press_keys(&mut app, keys);
        app
    };
    let with_task = |overview: Task, keys: &str| held(scheme, size, overview, keys);
    let details = |overview: Task| held_and_open(scheme, size, &overview);
    vec![
        ("retries-stopped-board", after("")),
        ("retries-stopped-list", after("\u{10}")),
        ("retries-stopped-both", after("\u{10}4\n")),
        ("retries-stopped-both-list", after("\u{10}4")),
        ("retries-allow", after("\u{10}r")),
        ("retries-allow-both", after("\u{10}4r")),
        ("retries-stopped-group", in_a_group("")),
        ("retries-stopped-group-list", in_a_group("\u{10}")),
        ("retries-stopped-group-folded", in_a_group("\u{10}z")),
        ("retries-held", with_task(waits_for_retry(), "")),
        ("retries-held-details", details(waits_for_retry())),
        ("retries-held-queued", with_task(queued_retry(), "")),
        ("retries-held-queued-details", details(queued_retry())),
        ("retries-held-prompt", with_task(queued_retry(), "E")),
        ("retries-held-take-over", with_task(queued_retry(), "T")),
    ]
}

#[test]
fn stopped_retries_are_said_at_the_top_in_the_list_and_on_the_tasks_that_wait_for_them() {
    crate::golden::golden_screens(&crate::golden::ALL, retry_stop_screens);
}

const SIZE: (u16, u16) = (120, 34);

fn screen(app: &mut App) -> String {
    text(&render(app, SIZE.0, SIZE.1))
}

/// The words of a dialog as they follow each other, whatever row they are in.
fn words(app: &mut App) -> String {
    let screen = screen(app);
    let words = screen.split(|char: char| char.is_whitespace() || char == '│');
    let words: Vec<&str> = words.filter(|word| !word.is_empty()).collect();
    words.join(" ")
}

/// What the rows between the first one and the names of the columns say beside the list, on a screen
/// where nothing is cut.
fn notices(app: &mut App) -> Vec<String> {
    let screen = text(&render(app, 180, 34));
    let rows = screen.lines().skip(1).map(|row| {
        let said = row.rsplit('│').next().unwrap_or_default();
        said.trim().to_owned()
    });
    rows.take_while(|row| !row.starts_with("Queued")).collect()
}

/// `app` with one task that works, and nothing stopped.
fn quiet() -> App {
    let mut app = app(
        Scheme::Plain,
        vec![task(1, TaskState::Running, "started", 5)],
    );
    render(&mut app, SIZE.0, SIZE.1);
    app
}

const STOPPED: &str = "Nook stopped the automatic retries: 5 failed in a row, the last one in task";

#[test]
fn the_two_stops_have_a_row_each_and_the_tasks_begin_below_them() {
    let retries = format!("□ {STOPPED} 7. ctrl+p and then r allows them again.");
    let project = "■ The project is stopped: the disk is full. ctrl+p and then s starts it again.";
    let first_task = |app: &mut App| {
        let screen = screen(app);
        screen.lines().position(|row| row.contains("Task number 1"))
    };
    let mut app = quiet();
    let above = first_task(&mut app);
    assert!(above.is_some());
    // The row is there also while nothing is said in it.
    assert_eq!(notices(&mut app), [""]);

    tell_retry_stop(&mut app, 1, Some(retry_stop(7)));
    assert_eq!(notices(&mut app), [retries.as_str()]);
    assert_eq!(first_task(&mut app), above);
    // How far the issues are read is still said, until something matters more.
    tell_sync(&mut app, Some(sync_of_three()));
    let both = notices(&mut app);
    assert_eq!(both.len(), 2, "{both:?}");
    assert_eq!(both[0], retries);
    assert!(both[1].contains("issues wait for you"), "{both:?}");
    assert_eq!(first_task(&mut app), above.map(|row| row + 1));

    tell_stop(&mut app, 1, true);
    assert_eq!(notices(&mut app), [project, &retries]);
    assert_eq!(first_task(&mut app), above.map(|row| row + 1));

    // A daemon that does not answer is more than a stopped project, and hides no other row.
    app.waits = Some(Duration::from_secs(9));
    let both = notices(&mut app);
    assert_eq!(both.len(), 2, "{both:?}");
    assert!(both[0].starts_with("Waiting for the daemon"), "{both:?}");
    assert_eq!(both[1], retries);
    app.waits = None;

    // Without a daemon, nobody knows what is stopped, and nothing can be allowed.
    app.daemon(1, Update::Lost("gone".to_owned()));
    let lost = notices(&mut app);
    assert_eq!(lost.len(), 1, "{lost:?}");
    assert!(lost[0].contains("Connection lost"), "{lost:?}");
}

#[test]
fn r_in_the_list_allows_the_retries_after_a_question() {
    let mut app = quiet();
    let project = app.spaces.shown().project.clone();
    tell_retry_stop(&mut app, 1, Some(retry_stop(7)));
    press_keys(&mut app, "\u{10}");
    let shown = screen(&mut app);
    assert!(shown.contains(". r allows them again."), "{shown}");
    assert!(shown.contains("r allow retries"), "{shown}");
    press_keys(&mut app, "r");
    let shown = words(&mut app);
    assert!(shown.contains(&format!("{STOPPED} 7")), "{shown}");
    app.asks.clear();
    press(&mut app, KeyCode::Enter);
    let ask = app.asks.pop().expect("nothing was asked");
    let (form, Asked::Project(work)) = answers::asked(ask) else {
        panic!("something else was asked");
    };
    assert_eq!(work, Work::AllowRetries(project));
    assert!(screen(&mut app).contains("Asking the daemon"));
    // Only the daemon says that they are allowed.
    assert!(app.spaces.shown().live.retry_stop().is_some());
    app.answered(answers::granted(&app, form, Asked::Project(work)));
    assert!(app.project_form.is_none());
    let done = Bottom::done("Allowed the automatic retries of app.");
    assert_eq!(app.bottom, done);

    tell_retry_stop(&mut app, 1, None);
    let shown = screen(&mut app);
    assert!(!shown.contains("allow retries"), "{shown}");
    assert!(!shown.contains('□'), "{shown}");
}

#[test]
fn r_does_nothing_while_the_retries_are_not_stopped() {
    let mut app = quiet();
    tell_stop(&mut app, 1, true);
    press_keys(&mut app, "\u{10}r");
    assert!(app.project_form.is_none());
    assert_eq!(said(&app), "");
    assert!(!screen(&mut app).contains("allow retries"));
    press_keys(&mut app, " ");
    assert!(!screen(&mut app).contains("allow its retries again"));

    let mut nothing = no_project(Scheme::Plain);
    press_keys(&mut nothing, "r");
    assert!(nothing.project_form.is_none() && nothing.asks.is_empty());
}

#[test]
fn the_list_of_the_keys_has_the_one_that_allows_the_retries_while_they_are_stopped() {
    let mut app = quiet();
    tell_retry_stop(&mut app, 1, Some(retry_stop(7)));
    press_keys(&mut app, "\u{10} ");
    let shown = screen(&mut app);
    assert!(shown.contains("allow its retries again"), "{shown}");
}

#[test]
fn the_dialog_says_that_a_stopped_project_has_to_be_started_too() {
    let mut app = quiet();
    tell_retry_stop(&mut app, 1, Some(retry_stop(7)));
    press_keys(&mut app, "\u{10}r");
    let shown = words(&mut app);
    let once = "each task that has retries left is retried.";
    assert!(shown.contains(once), "{shown}");
    tell_stop(&mut app, 1, true);
    let shown = words(&mut app);
    let both = "is retried once you also start the project.";
    assert!(shown.contains(both), "{shown}");
}

#[test]
fn an_answer_after_the_dialog_was_closed_says_whether_the_retries_are_allowed() {
    let mut app = managing(Scheme::Plain);
    let change = Change::AllowRetries(app.spaces.shown().project.clone());
    app.answered(answers::project_changed(99, change, Err("no".to_owned())));
    let said = "The automatic retries of app were not allowed: no";
    assert_eq!(app.bottom, Bottom::Wrong(said.to_owned()));
}

#[test]
fn a_group_names_the_project_whose_retries_are_stopped_and_r_needs_one_of_them() {
    let one = |number| vec![task(number, TaskState::Running, "started", 5)];
    let mut app = all_in_shop(&[("api", one(1)), ("web", one(2))]);
    let choose = "Choose one project of the group to allow its automatic retries.";
    press_keys(&mut app, "\u{10}r");
    assert_eq!(said(&app), "");
    let web = card_in(&app, "web", 2).space;
    tell_retry_stop(&mut app, web, Some(retry_stop(2)));
    let notice = format!("□ web: {STOPPED} 2. In the list, r allows them again.");
    assert_eq!(notices(&mut app), [notice]);
    let shown = screen(&mut app);
    assert!(!shown.contains("allow retries"), "{shown}");
    let marked = |app: &mut App, name: &str| {
        let shown = screen(app);
        let mut rows = shown.lines().filter_map(|row| row.split('│').next());
        rows.any(|row| row.contains(name) && row.contains('□'))
    };
    // An open group leaves the mark to its projects.
    assert!(marked(&mut app, "web"));
    assert!(!marked(&mut app, "shop"));

    press_keys(&mut app, "r");
    assert!(app.project_form.is_none());
    assert_eq!(said(&app), choose);
    press_keys(&mut app, "12r");
    let open = app.project_form.as_ref().map(|form| form.change.clone());
    assert_eq!(open, Some(Change::AllowRetries(name("web"))));

    press(&mut app, KeyCode::Esc);
    assert!(app.project_form.is_none());
    app.show_entry(&group("shop"));
    press_keys(&mut app, "z");
    assert!(marked(&mut app, "shop"), "{}", screen(&mut app));
}

#[test]
fn a_task_whose_retry_is_held_back_says_so_and_what_to_do() {
    let in_state = |state| Task {
        state,
        ..if state.is_pending() {
            queued_retry()
        } else {
            waits_for_retry()
        }
    };
    for (state, says) in [
        (TaskState::Failed, "test: exit code 1 · retries stopped"),
        (TaskState::Error, "test: exit code 1 · retries stopped"),
        (TaskState::Queued, "retries stopped"),
        // It says for whom it waits, and the rest in its details.
        (TaskState::Waiting, ""),
    ] {
        let overview = in_state(state);
        let mut app = held(Scheme::Plain, SIZE, overview.clone(), "");
        let shown = screen(&mut app);
        assert!(shown.contains(says), "{says}\n{shown}");
        // The smallest screen has room for both.
        let mut app = held_and_open(Scheme::Plain, (80, 24), &overview);
        let shown = text(&render(&mut app, 80, 24));
        let both = ["retries stopped", "r in the list allows all, T only this"];
        for says in both {
            assert!(shown.contains(says), "{state}: {says}\n{shown}");
        }

        // As soon as they are allowed, none of that is said.
        tell_retry_stop(&mut app, 1, None);
        let shown = text(&render(&mut app, 80, 24));
        for says in both {
            assert!(!shown.contains(says), "{state}: {says}\n{shown}");
        }
        assert!(shown.contains("next: the agent"), "{state}\n{shown}");
    }
}

#[test]
fn the_details_say_how_many_retries_a_held_task_had() {
    for overview in [failed_with_retries(1, None), queued_retry()] {
        let mut app = held_and_open(Scheme::Plain, SIZE, &overview);
        let shown = screen(&mut app);
        assert!(shown.contains("stopped · retries: 1 of 2"), "{shown}");
        // One that waits for its turn has nothing to say about them.
        tell_retry_stop(&mut app, 1, None);
        let shown = screen(&mut app);
        let has_failed = overview.state == TaskState::Failed;
        assert_eq!(shown.contains("retries: "), has_failed, "{shown}");
    }
    // It had none yet.
    let mut app = held_and_open(Scheme::Plain, SIZE, &waits_for_retry());
    let shown = screen(&mut app);
    assert!(!shown.contains("retries: 0"), "{shown}");
}

#[test]
fn the_narrowest_card_still_says_that_the_retries_are_stopped() {
    let overview = Task {
        queue_hold: Some(Box::new(Hold::Retries)),
        ..waits_for_retry()
    };
    let fitted = |room| crate::card::fit_reason(&overview, here(), room, true);
    assert_eq!(fitted(35), "test: exit code 1 · retries stopped");
    assert_eq!(fitted(15), "retries stopped");
    for room in 0..40 {
        let text = fitted(room);
        assert!(crate::text::width(&text) <= room, "{room}: {text}");
    }
}

#[test]
fn t_takes_the_retry_that_waits_in_the_queue_and_says_so() {
    let mut app = held(Scheme::Plain, SIZE, queued_retry(), " ");
    let shown = screen(&mut app);
    assert!(shown.contains("start the waiting retry"), "{shown}");

    let mut app = held(Scheme::Plain, SIZE, queued_retry(), "T");
    let shown = screen(&mut app);
    assert!(shown.contains("The retry that waits in the queue becomes yours"));
    assert!(!shown.contains("it remembers nothing"), "{shown}");
    app.asks.clear();
    press(&mut app, KeyCode::Enter);
    let Some((_, Asked::Do(_, _, request))) = answers::all(&app.asks).pop() else {
        panic!("{}", screen(&mut app));
    };
    assert!(
        matches!(&*request, Request::RetryTask { task, .. } if *task == id(1)),
        "{request:?}"
    );

    // Without the stop, it starts by itself.
    let mut app = with_text(Scheme::Plain, SIZE, queued_retry(), "T");
    assert!(app.form.is_none(), "{}", screen(&mut app));
    // One that failed gets a new conversation, as always.
    let mut app = held(Scheme::Plain, SIZE, waits_for_retry(), " ");
    let shown = screen(&mut app);
    assert!(shown.contains("retry in a new one"), "{shown}");
    let mut app = held(Scheme::Plain, SIZE, waits_for_retry(), "T");
    let shown = screen(&mut app);
    assert!(shown.contains("it remembers nothing"), "{shown}");
}

#[test]
fn what_is_added_for_a_held_retry_says_when_the_agent_gets_it() {
    let once = "once the automatic retries of the project are allowed again";
    let shown = |overview, is_held| {
        let board = if is_held { held } else { with_text };
        board(Scheme::Plain, SIZE, overview, "E")
    };
    for (overview, waits) in [
        (waits_for_retry(), true),
        (queued_retry(), true),
        (waits_for_retry(), false),
        (queued_retry(), false),
    ] {
        let mut app = shown(overview, waits);
        let shown = words(&mut app);
        assert!(shown.contains("Nook retries the task by itself"), "{shown}");
        assert_eq!(shown.contains(once), waits, "{shown}");
        type_keys(&mut app, "Keep it");
        app.asks.clear();
        press(&mut app, KeyCode::Enter);
        let Some((_, Asked::Do(_, _, request))) = answers::all(&app.asks).pop() else {
            panic!("{}", screen(&mut app));
        };
        let Request::EditPrompt { new, .. } = *request else {
            panic!("{request:?}");
        };
        assert_eq!(new.expects, Some(Expected::AutoRetry));
    }
}
