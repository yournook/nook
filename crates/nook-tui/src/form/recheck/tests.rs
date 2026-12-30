use nook_protocol::protocol::Request;
use nook_protocol::task::{Task, TaskState};

use crate::app::App;
use crate::fixtures::*;
use crate::form::tests::{SIZES, board, nothing_sent, only_request};
use crate::reader::Read;
use crate::theme::Scheme;

use ratatui::crossterm::event::KeyCode;

/// The details of [`did_not_finish`] after `keys`.
fn more_time_after(keys: &str) -> App {
    let (overview, results) = did_not_finish();
    let mut app = app(Scheme::Plain, vec![overview]);
    render(&mut app, 120, 34);
    open(&mut app, results, &named);
    type_keys(&mut app, keys);
    render(&mut app, 120, 34);
    app
}

fn more_time_of(app: &mut App) -> Vec<(String, u64)> {
    match only_request(app).2 {
        Request::RecheckTask { more_time, .. } => more_time
            .into_iter()
            .map(|gate| (gate.name, gate.timeout.as_secs()))
            .collect(),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_gate_that_did_not_finish_gets_twice_its_limit_or_the_one_that_the_user_writes() {
    let mut app = more_time_after("c");
    let form = app.form.as_ref().unwrap();
    assert!(form.more_time);
    assert_eq!(form.text.text(), "mutants 90m");
    let shown = screen(&mut app, (120, 34));
    for line in [
        "Give task 21 more time?",
        "mutants did not finish in 45m.",
        "An empty field runs every gate again instead.",
    ] {
        assert!(shown.contains(line), "{line}: {shown}");
    }
    app.asks.clear();
    press(&mut app, KeyCode::Enter);
    assert_eq!(more_time_of(&mut app), [("mutants".to_owned(), 90 * 60)]);

    let mut app = more_time_after("c");
    for _ in 0.."90m".len() {
        press(&mut app, KeyCode::Backspace);
    }
    type_keys(&mut app, "2h");
    app.asks.clear();
    press(&mut app, KeyCode::Enter);
    assert_eq!(more_time_of(&mut app), [("mutants".to_owned(), 2 * 3600)]);
}

#[test]
fn a_recheck_waits_until_it_is_known_which_gates_did_not_finish() {
    for size in SIZES {
        let (overview, results) = did_not_finish();
        let mut app = app(Scheme::Plain, vec![overview]);
        render(&mut app, size.0, size.1);
        type_keys(&mut app, "c");
        let shown = screen(&mut app, size);
        assert!(shown.contains("Reading which gates"), "{shown}");
        press(&mut app, KeyCode::Enter);
        nothing_sent(&mut app);

        give_results(&mut app, results);
        press(&mut app, KeyCode::Enter);
        nothing_sent(&mut app);
        let shown = screen(&mut app, size);
        assert!(shown.contains("mutants 90m"), "{shown}");

        press(&mut app, KeyCode::Enter);
        assert_eq!(more_time_of(&mut app), [("mutants".to_owned(), 90 * 60)]);
    }
}

#[test]
fn a_recheck_says_if_it_cannot_be_known_which_gates_did_not_finish() {
    let mut app = app(Scheme::Plain, vec![did_not_finish().0]);
    render(&mut app, 80, 24);
    type_keys(&mut app, "c");
    let wanted = app.wanted().unwrap();
    app.read(Read::Results {
        project: wanted.project,
        task: wanted.task,
        revision: wanted.revision,
        results: Err("no space left".to_owned()),
    });
    let shown = screen(&mut app, (80, 24));
    assert!(shown.contains("no space left"), "{shown}");
    press(&mut app, KeyCode::Enter);
    assert_eq!(more_time_of(&mut app), []);
}

#[test]
fn an_empty_field_rechecks_every_gate_and_a_wrong_limit_is_refused() {
    let mut app = more_time_after("c");
    for _ in 0.."mutants 90m".len() {
        press(&mut app, KeyCode::Backspace);
    }
    app.asks.clear();
    press(&mut app, KeyCode::Enter);
    assert_eq!(more_time_of(&mut app), []);

    for (typed, error) in [
        ("soon", "Invalid duration \"soon\""),
        ("90m more", "Write a gate and its limit in each line"),
    ] {
        let mut app = more_time_after("c");
        for _ in 0.."90m".len() {
            press(&mut app, KeyCode::Backspace);
        }
        type_keys(&mut app, typed);
        app.asks.clear();
        press(&mut app, KeyCode::Enter);
        let form = app.form.as_ref().unwrap();
        let shown = form.error.as_deref().unwrap_or_default();
        assert!(shown.starts_with(error), "{shown}");
        nothing_sent(&mut app);
    }
}

#[test]
fn the_question_of_an_approval_says_which_gate_did_not_finish() {
    let (overview, mut results) = did_not_finish();
    let overview = Task {
        state: TaskState::NeedsReview,
        reason: "why".to_owned(),
        ..overview
    };
    for check in &mut results.details.checks {
        check.result.on_fail = nook_protocol::config::OnFail::Review;
    }
    let mut app = app(Scheme::Plain, vec![overview]);
    render(&mut app, 120, 34);
    open(&mut app, results, &named);

    type_keys(&mut app, "a");

    let shown = screen(&mut app, (120, 34));
    for line in [
        "mutants did not finish in 45m.",
        "It was not checked to its end. c gives it more time.",
    ] {
        assert!(shown.contains(line), "{line}: {shown}");
    }
}

#[test]
fn a_task_whose_gates_finished_is_checked_again_without_a_question_about_time() {
    let mut app = board(TaskState::Failed, (120, 34));
    give_results(&mut app, results(&task(1, TaskState::Failed, "why", 1)));
    type_keys(&mut app, "c");
    render(&mut app, 120, 34);
    let form = app.form.as_ref().unwrap();
    assert!(!form.more_time);
    assert_eq!(form.rows(), []);
    app.asks.clear();
    press(&mut app, KeyCode::Enter);
    assert_eq!(more_time_of(&mut app), []);
}

#[test]
fn only_the_question_of_a_recheck_offers_the_gates_that_did_not_finish() {
    let mut app = more_time_after("D");
    let shown = screen(&mut app, (120, 34));
    assert!(shown.contains("Drop task 21?"), "{shown}");
    assert!(!shown.contains("mutants 90m"), "{shown}");
    app.asks.clear();
    press(&mut app, KeyCode::Enter);
    match only_request(&mut app).2 {
        Request::DropTask { note, .. } => assert_eq!(note, None),
        other => panic!("{other:?}"),
    }
}
