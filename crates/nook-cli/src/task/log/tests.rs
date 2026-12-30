use nook_core::records::status::StepLog;
use nook_core::records::task::TaskId;

use super::choose;

fn log(run: u32, step: &str, name: &str) -> StepLog {
    StepLog {
        step: step.to_owned(),
        run,
        name: name.to_owned(),
        ended: true,
        stdout: format!("{step}.stdout").into(),
        stderr: format!("{step}.stderr").into(),
    }
}

/// The logs of a task whose second run was a recheck, and whose third has none yet.
fn logs() -> Vec<StepLog> {
    vec![
        log(1, "setup", "setup"),
        log(1, "agent", "agent"),
        log(1, "check-1", "fmt"),
        log(1, "check-2", "test"),
        // Not the second check.
        log(1, "check-3", "check-2"),
        log(2, "run-2/check-1", "fmt"),
        log(2, "run-2/check-2", "lint"),
    ]
}

/// The ID of the step whose log is chosen, or the error.
fn chosen(logs: &[StepLog], step: &str, run: Option<u32>) -> Result<String, String> {
    let id = TaskId::new(7).expect("the ID is valid");
    choose(id, 3, logs, step, run)
        .map(|log| log.step.clone())
        .map_err(|error| error.to_string())
}

#[test]
fn the_log_is_of_the_given_run_or_else_of_the_latest_that_has_the_step() {
    for (step, run, expected) in [
        ("setup", None, "setup"),
        ("setup", Some(1), "setup"),
        ("agent", None, "agent"),
        ("fmt", None, "run-2/check-1"),
        ("fmt", Some(1), "check-1"),
        ("fmt", Some(2), "run-2/check-1"),
        // Without a run, this is the ID of a step of the first one.
        ("check-1", None, "check-1"),
        ("check-1", Some(1), "check-1"),
        ("check-1", Some(2), "run-2/check-1"),
        ("run-2/check-1", None, "run-2/check-1"),
        ("run-2/check-1", Some(2), "run-2/check-1"),
        // A name comes before an ID, but only in the given run.
        ("check-2", None, "check-3"),
        ("check-2", Some(1), "check-3"),
        ("check-2", Some(2), "run-2/check-2"),
    ] {
        let found = chosen(&logs(), step, run);
        assert_eq!(found.as_deref(), Ok(expected), "{step} {run:?}");
    }
}

#[test]
fn a_check_that_ran_again_in_its_run_has_the_same_names() {
    let logs = [
        log(1, "pass-2/check-1", "fmt"),
        log(2, "run-2/pass-2/check-1", "fmt"),
    ];

    for (step, run, expected) in [
        ("fmt", None, "run-2/pass-2/check-1"),
        ("fmt", Some(1), "pass-2/check-1"),
        ("check-1", Some(1), "pass-2/check-1"),
        ("check-1", Some(2), "run-2/pass-2/check-1"),
        ("pass-2/check-1", None, "pass-2/check-1"),
        ("pass-2/check-1", Some(1), "pass-2/check-1"),
        ("pass-2/check-1", Some(2), "run-2/pass-2/check-1"),
    ] {
        let found = chosen(&logs, step, run);
        assert_eq!(found.as_deref(), Ok(expected), "{step} {run:?}");
    }
}

#[test]
fn the_error_says_which_runs_or_steps_there_are() {
    let steps = "the steps with a log are: setup, agent, fmt (check-1), test (check-2), \
                 check-2 (check-3), fmt (run-2/check-1), lint (run-2/check-2)";
    for (step, run, expected) in [
        ("fmt", Some(0), "no run 0; its runs are: 1, 2, 3"),
        ("fmt", Some(4), "no run 4; its runs are: 1, 2, 3"),
        (
            "agent",
            Some(2),
            "no log of \"agent\" in run 2; the runs with one are: 1",
        ),
        (
            "fmt",
            Some(3),
            "no log of \"fmt\" in run 3; the runs with one are: 1, 2",
        ),
        (
            "run-2/check-1",
            Some(1),
            "no log of \"run-2/check-1\" in run 1; the runs with one are: 2",
        ),
        (
            "nope",
            Some(1),
            &format!("no log of \"nope\" in run 1; {steps}"),
        ),
        ("nope", None, &format!("no log of \"nope\"; {steps}")),
    ] {
        let error = chosen(&logs(), step, run);
        assert_eq!(error, Err(format!("task 7 has {expected}")));
    }
}

#[test]
fn the_error_names_the_last_run_if_only_that_has_the_step() {
    let logs = [log(3, "run-3/check-1", "fmt")];

    for run in [None, Some(1)] {
        let error = chosen(&logs, "check-1", run).expect_err("run 1 has no log");
        assert!(error.ends_with("; the runs with one are: 3"), "{error}");
    }
}

#[test]
fn a_task_without_logs_says_so() {
    for (run, of_run) in [(None, ""), (Some(3), " in run 3")] {
        let error = format!("task 7 has no log of \"fmt\"{of_run}: no step of it has a log");
        assert_eq!(chosen(&[], "fmt", run), Err(error));
    }
}
