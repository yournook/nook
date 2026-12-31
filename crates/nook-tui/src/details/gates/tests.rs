use std::time::Duration;

use nook_protocol::config::OnFail;
use nook_protocol::limit::GateLimit;
use nook_protocol::status::{StepLog, UnfinishedState};
use nook_protocol::task::{Task, TaskState};

use crate::details::Pane;
use crate::details::tests::{SIZE, opened, place, press_and_read, screen};
use crate::fixtures::*;
use crate::reader::Results;

use ratatui::crossterm::event::KeyCode;

#[test]
fn the_signal_of_a_file_shows_its_diff_and_that_of_a_gate_its_log() {
    let (overview, results) = several_signals();
    let mut app = opened(overview, results, &named);

    let first = screen(&mut app);
    assert!(first.contains("file tests/login.rs"), "{first}");
    assert!(first.contains("+the new line"), "{first}");

    press_and_read(&mut app, KeyCode::Char('j'));
    let gate = press_and_read(&mut app, KeyCode::Char('j'));
    assert!(gate.contains("Log of lint, standard output"), "{gate}");
    assert!(
        gate.contains("the output in /logs/check-2.stdout"),
        "{gate}"
    );
    let errors = press_and_read(&mut app, KeyCode::Char('e'));
    assert!(
        errors.contains("the output in /logs/check-2.stderr"),
        "{errors}"
    );
}

#[test]
fn a_gate_with_a_limit_of_the_user_says_so_whether_it_finished_or_not() {
    let limit = Duration::from_mins(90);
    let (overview, _) = did_not_finish();
    let mut finished = checked(results(&overview), "mutants", 0, OnFail::Fail);
    finished.details.checks[0].result.timeout = limit;
    let stopped = timed_out(results(&overview), "slow", limit);
    for (name, mut results, row) in [
        ("mutants", finished, "mutants  with your limit 90m"),
        ("slow", stopped, "slow  did not finish in 90m, your limit"),
    ] {
        results.details.limits = vec![GateLimit {
            name: name.to_owned(),
            timeout: limit,
        }];
        let mut app = opened(overview.clone(), results, &named);
        // The list has the whole width here, and so room for the whole row.
        let shown = text(&render(&mut app, 80, 40));
        assert!(shown.contains(row), "no {row:?} on:\n{shown}");
    }
}

#[test]
fn a_conversation_goes_on_with_the_gates_until_it_waits_for_the_user() {
    let mut overview = waits_for_the_user(1);
    overview.activity = None;
    let mut app = opened(overview.clone(), results(&overview), &named);
    let talks = screen(&mut app);
    assert!(talks.contains("Talking with you"), "{talks}");
    assert!(talks.contains("Next: the gates"), "{talks}");

    // No event says that it waits, or that it goes on, so the details are read again then.
    let mut is_read_again = |waits| {
        let before = app.wanted().unwrap().revision;
        act(&mut app, 1, 240, waits);
        app.wanted().unwrap().revision != before
    };
    assert!(is_read_again(true));
    assert!(!is_read_again(true));
    assert!(is_read_again(false));
    assert!(!is_read_again(false));
    assert!(is_read_again(true));
    let waiting = app.spaces.shown().live.task(overview.id).unwrap().clone();
    give_results(&mut app, results(&waiting));
    let waits = screen(&mut app);
    assert!(waits.contains("Waits for you  Quiet 4m"), "{waits}");
    let next = "i shows the agent, so that you can answer it";
    assert!(waits.contains(next), "{waits}");
    // Another task that waits is none of its business.
    let before = app.wanted().unwrap().revision;
    act(&mut app, 2, 240, false);
    assert_eq!(app.wanted().unwrap().revision, before);
}

#[test]
fn an_agent_that_solves_a_conflict_before_the_gates_says_with_what() {
    let shown = |from| {
        let overview = Task {
            previous_state: Some(from),
            ..conflicting_with_base(TaskState::Running)
        };
        screen(&mut opened(overview.clone(), results(&overview), &named))
    };
    let solves = shown(TaskState::Verifying);
    let says = "Working  The agent solves the conflict with main";
    assert!(solves.contains(says), "{solves}");
    let works = shown(TaskState::Preparing);
    assert!(works.contains("Working  The agent works"), "{works}");
}

#[test]
fn a_log_is_followed_while_its_step_runs_until_the_user_scrolls_up() {
    let overview = task(1, TaskState::Running, "setup finished", 60);
    let running = |ended| {
        let mut results = results(&overview);
        results.details.logs = vec![log("setup", "setup", true), log("agent", "agent", ended)];
        results
    };
    let lines = |from: u32, to: u32| {
        let lines = (from..to).map(|number| format!("line {number}.\n"));
        [lines.collect::<String>(), String::new()]
    };
    let mut app = opened(overview.clone(), running(false), &|_| lines(0, 100));
    assert!(app.wanted().unwrap().grows);
    assert!(screen(&mut app).contains("line 99."));

    answer(&mut app, &|_| lines(100, 200));
    assert!(screen(&mut app).contains("line 199."));

    press(&mut app, KeyCode::Char('l'));
    press(&mut app, KeyCode::Char('k'));
    let before = screen(&mut app);
    answer(&mut app, &|_| lines(200, 300));
    let after = screen(&mut app);
    assert!(before.contains("line 198.") && !before.contains("line 199."));
    assert!(after.contains("line 198.") && !after.contains("line 199."));

    // The end of the step changes what is wanted, but not the place.
    let reading = app.wanted().unwrap().reading;
    let ended = running(true).details;
    give_results(
        &mut app,
        Results {
            details: ended,
            commits: Ok(Vec::new()),
            running_gate: None,
        },
    );
    press(&mut app, KeyCode::Char('h'));
    let wanted = app.wanted().unwrap();
    assert!(!wanted.grows || wanted.reading != reading);
}

#[test]
fn the_teardown_is_among_the_logs_and_is_no_gate() {
    let overview = task(1, TaskState::Error, "the agent did not start", 60);
    let mut results = results(&overview);
    results.details.checks.clear();
    results.details.logs = vec![log("teardown", "teardown", false)];

    let shown = screen(&mut opened(overview, results, &named));

    // It is the end of a row only in the list. Above that, it is what there is to look at.
    let rows: Vec<_> = shown.lines().collect();
    let logs = rows.iter().position(|row| row.contains("│ Logs ")).unwrap();
    assert!(rows[logs + 1].contains(" Teardown "), "{shown}");
    assert!(!shown.contains("│ Gates"), "{shown}");
}

#[test]
fn the_log_of_a_step_has_its_name_as_heading_and_a_mark_until_the_step_ended() {
    let overview = task(1, TaskState::Running, "setup finished", 60);
    let mut results = results(&overview);
    results.details.runs = 2;
    results.details.logs = vec![
        log("agent", "agent", true),
        StepLog {
            run: 2,
            ..log("run-2/setup", "setup", true)
        },
        StepLog {
            run: 2,
            ..log("run-2/agent", "agent", false)
        },
    ];
    let mut app = opened(overview, results, &named);

    // The `▸` of a row says that it is chosen, the mark after it that the step runs.
    let running = screen(&mut app);
    assert!(running.contains("▸ ⠋ Agent  run 2 "), "{running}");
    assert!(running.contains(" Log of agent  run 2, "), "{running}");

    let ended = press_and_read(&mut app, KeyCode::Char('k'));
    assert!(ended.contains("▸ Setup  run 2 "), "{ended}");
    assert!(!ended.contains("▸ ⠋"), "{ended}");
    assert!(ended.contains("  ⠋ Agent  run 2 "), "{ended}");
    assert!(ended.contains(" Log of setup  run 2, "), "{ended}");

    let first = press_and_read(&mut app, KeyCode::Char('k'));
    assert!(first.contains("▸ Agent   "), "{first}");
    assert!(!first.contains("▸ ⠋"), "{first}");
    assert!(first.contains(" Log of agent, "), "{first}");
}

/// The marks and the names of the gates in the list, from the top to the bottom.
fn listed<'a>(shown: &str, gates: &[&'a str]) -> Vec<&'a str> {
    let mut found: Vec<_> = { gates.iter() }
        .filter(|gate| shown.contains(**gate))
        .map(|gate| (place(shown, gate).1, *gate))
        .collect();
    found.sort_unstable();
    found.into_iter().map(|(_, gate)| gate).collect()
}

#[test]
fn a_gate_that_has_not_run_yet_is_listed_and_keeps_the_choice_when_it_starts() {
    let (overview, results) = third_gate_runs();
    let mut app = opened(overview, results.clone(), &named);
    let shown = screen(&mut app);
    let gates = ["✓ format", "✓ lint", "⠋ test", "· mutants"];
    assert_eq!(listed(&shown, &gates), gates, "{shown}");
    assert!(!shown.contains("did not run"), "{shown}");

    press(&mut app, KeyCode::Char('j'));
    let shown = screen(&mut app);
    assert!(shown.contains("▸ · mutants"), "{shown}");
    assert!(shown.contains("It has not run yet."), "{shown}");

    // Now it runs, and its log is shown.
    put(&mut app, verifying(19, (4, 4, "mutants"), 1));
    let mut results = checked(results, "test", 0, OnFail::Fail);
    results.details.logs.retain(|log| log.step != "check-3");
    results.details.logs.push(log("check-3", "test", true));
    results.details.logs.push(log("check-4", "mutants", false));
    let results = unfinished(results, &[("mutants", UnfinishedState::Running)]);
    give_results(&mut app, results);
    answer(&mut app, &named);
    let shown = screen(&mut app);
    assert!(shown.contains("/logs/check-4.stdout"), "{shown}");
    assert!(!shown.contains("It has not run yet."), "{shown}");
    assert!(!shown.contains("· mutants"), "{shown}");
}

#[test]
fn a_gate_that_did_not_run_says_so_in_the_list_and_when_it_is_chosen() {
    let (overview, results) = second_gate_failed();
    let mut app = opened(overview, results, &named);
    let shown = screen(&mut app);
    let gates = ["✓ format", "✗ lint", "- mutants", "- coverage"];
    assert_eq!(listed(&shown, &gates), gates, "{shown}");
    for gate in ["- mutants", "- coverage"] {
        let row = shown.lines().find(|row| row.contains(gate)).unwrap();
        assert!(row.contains("  Did not run"), "{row}");
    }

    click(&mut app, place(&shown, "- mutants"));
    let shown = screen(&mut app);
    assert!(shown.contains("It did not run."), "{shown}");
    assert!(!shown.contains("It has not run yet."), "{shown}");
}

#[test]
fn the_gates_that_have_not_run_are_listed_with_those_of_their_run() {
    let (mut overview, mut results) = second_gate_failed();
    overview.state = TaskState::Verifying;
    results.details.task.state = TaskState::Verifying;
    let old = results.details.unfinished_checks.clone();
    results.details.runs = 2;
    let mut results = unfinished(results, &[("fresh", UnfinishedState::ToCome)]);
    results.details.unfinished_checks.extend(old);
    let mut app = opened(overview, results, &named);
    assert!(!screen(&mut app).contains("run 1 of 2"));
    open_more(&mut app);

    let shown = screen(&mut app);

    let rows = [
        "Gates  run 2 of 2",
        "· fresh",
        "Gates  run 1 of 2",
        "✗ lint",
        "- mutants",
    ];
    assert_eq!(listed(&shown, &rows), rows, "{shown}");
    assert_eq!(shown.matches("- mutants").count(), 1, "{shown}");
    assert_eq!(shown.matches("· fresh").count(), 1, "{shown}");
}

#[test]
fn q_goes_one_step_back_and_the_cross_and_a_click_outside_close() {
    let (overview, results) = several_signals();
    let mut app = opened(overview, results.clone(), &named);
    press(&mut app, KeyCode::Enter);
    assert_eq!(app.details.as_ref().unwrap().pane, Pane::Text);
    press(&mut app, KeyCode::Char('q'));
    assert_eq!(app.details.as_ref().unwrap().pane, Pane::List);
    press(&mut app, KeyCode::Char('q'));
    assert!(app.details.is_none());
    assert_eq!(app.bottom, crate::app::Bottom::Keys);

    for size in [(80, 24), SIZE] {
        for at in [None, Some((0, 5))] {
            open(&mut app, results.clone(), &named);
            let shown = text(&render(&mut app, size.0, size.1));
            click(&mut app, at.unwrap_or_else(|| place(&shown, "✕")));
            assert!(app.details.is_none(), "{size:?} {at:?}");
        }
    }
}
