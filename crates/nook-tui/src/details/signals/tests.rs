use nook_protocol::event::{SignalKind, Subject};
use nook_protocol::status::{CheckReport, StepLog};
use nook_protocol::task::{Task, TaskState};

use crate::details::tests::{opened, place, press_and_read, screen};
use crate::fixtures::*;
use crate::reader::Read;
use crate::theme::Scheme;

use ratatui::crossterm::event::KeyCode;

#[test]
fn looking_at_every_signal_leaves_none_that_was_not_looked_at() {
    let (overview, results) = several_signals();
    let mut app = opened(overview, results.clone(), &named);
    let mut seen = vec![screen(&mut app)];
    for _ in 0..3 {
        seen.push(press_and_read(&mut app, KeyCode::Char('j')));
    }
    for (screen, count) in seen.iter().zip(1..) {
        let expected = format!("{count} of 4 looked at");
        assert!(screen.contains(&expected), "{screen}");
    }

    // Closing it forgets nothing.
    press(&mut app, KeyCode::Char('q'));
    open(&mut app, results.clone(), &named);
    assert!(screen(&mut app).contains("4 of 4 looked at"));

    // The same in another commit of the run says nothing new.
    let mut again = results;
    again.details.commit = Some("another".to_owned());
    give_results(&mut app, again);
    answer(&mut app, &named);
    assert!(screen(&mut app).contains("4 of 4 looked at"));
}

#[test]
fn a_signal_whose_evidence_is_not_shown_was_not_looked_at() {
    let (overview, results) = several_signals();
    let mut app = app(Scheme::Plain, vec![overview]);
    screen(&mut app);
    app.open_details();
    app.settle_details();
    give_results(&mut app, results);
    assert!(screen(&mut app).contains("0 of 4 looked at"));

    let reading = app.wanted().unwrap().reading;
    app.read(Read::Text {
        reading,
        text: Err("git has ended".to_owned()),
    });

    let screen = screen(&mut app);
    assert!(
        screen.contains("Could not read it: git has ended"),
        "{screen}"
    );
    assert!(screen.contains("0 of 4 looked at"), "{screen}");
}

#[test]
fn a_signal_without_evidence_shows_what_it_says() {
    let overview = task(1, TaskState::NeedsReview, "nothing changed", 60);
    let mut results = results(&overview);
    let gone = Subject::Check {
        name: "gone".to_owned(),
    };
    results.details.signals = vec![
        signal(SignalKind::NothingChanged, None, "The task changed nothing"),
        signal(SignalKind::GateNotPassed, Some(gone), "gone: exit code 1"),
    ];
    let mut app = opened(overview, results, &named);

    assert!(screen(&mut app).contains("The task changed nothing"));
    press(&mut app, KeyCode::Char('j'));
    assert!(screen(&mut app).contains("gone: exit code 1"));
}

#[test]
fn after_a_recheck_the_signal_shows_the_log_of_the_last_run() {
    let (overview, first) = several_signals();
    let mut again = first.clone();
    again.details.runs = 2;
    for check in first.details.checks {
        let step = format!("run-2/{}", check.step);
        again.details.logs.push(StepLog {
            run: 2,
            ..log(&step, &check.result.name, true)
        });
        again.details.checks.push(CheckReport {
            step,
            run: 2,
            ..check
        });
    }
    let lint = Subject::Check {
        name: "lint".to_owned(),
    };
    again.details.signals = vec![signal(
        SignalKind::ResultChanged,
        Some(lint),
        "lint: passed before, exit code 1 now",
    )];
    let mut app = opened(overview, again, &named);

    let shown = screen(&mut app);
    assert!(shown.contains("/logs/run-2/check-2.stdout"), "{shown}");
    open_more(&mut app);
    let shown = screen(&mut app);
    let (_, last) = place(&shown, "Gates  run 2 of 2");
    let (_, earlier) = place(&shown, "Gates  run 1 of 2");
    assert!(last < earlier, "{shown}");
}

#[test]
fn the_signals_of_another_run_have_to_be_looked_at_again() {
    let (overview, mut results) = several_signals();
    let mut app = opened(overview.clone(), results.clone(), &named);
    press_and_read(&mut app, KeyCode::Char('j'));
    assert!(screen(&mut app).contains("2 of 4 looked at"));

    results.details.runs = 2;
    put(
        &mut app,
        Task {
            runs: 2,
            ..overview
        },
    );
    give_results(&mut app, results);

    assert!(screen(&mut app).contains("1 of 4 looked at"));
}
