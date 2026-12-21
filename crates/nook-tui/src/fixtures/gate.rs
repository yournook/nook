//! Gates that run, wait, did not finish, or did not run.

use std::time::Duration;

use nook_core::config::OnFail;
use nook_core::event::{CheckOutcome, CheckStarted, CheckWaiting, OtherTask};
use nook_core::status::{UnfinishedCheck, UnfinishedState};
use nook_core::subscription::TaskOverview;
use nook_core::task::{TaskId, TaskState};

use super::*;
use crate::reader::{Results, RunningGate};

pub(crate) fn verifying(id: u64, gate: (u32, u32, &str), seconds: u64) -> TaskOverview {
    TaskOverview {
        running_check: Some(CheckStarted {
            name: gate.2.to_owned(),
            number: gate.0,
            total: gate.1,
        }),
        previous_state: Some(TaskState::Running),
        ..task(id, TaskState::Verifying, "the agent exited", seconds)
    }
}

/// A task whose last gate `name` waits for that of task 19 of the project `of`, or of
/// its own project.
pub(crate) fn waiting(id: u64, name: &str, of: Option<&str>, seconds: u64) -> TaskOverview {
    let mut overview = TaskOverview {
        running_check: None,
        ..verifying(id, (4, 4, name), seconds)
    };
    overview.task.waiting_check = Some(Box::new(CheckWaiting {
        name: name.to_owned(),
        number: 4,
        total: 4,
        waits_for: OtherTask {
            project: of.map(|name| name.parse().unwrap()),
            task: TaskId::new(19).unwrap(),
        },
    }));
    overview
}

/// Adds a check that was stopped at its limit of `limit`, and its log.
pub(crate) fn timed_out(results: Results, name: &str, limit: Duration) -> Results {
    let mut results = checked(results, name, 0, OnFail::Fail);
    if let Some(check) = results.details.checks.last_mut() {
        check.result.outcome = CheckOutcome::TimedOut;
        check.result.exit_code = None;
        check.result.duration = limit;
        check.result.timeout = Some(limit);
    }
    results
}

/// Task 21, which failed because its gate `mutants` did not finish within 45 minutes,
/// after `lint` passed.
pub(crate) fn did_not_finish() -> (TaskOverview, Results) {
    let overview = TaskOverview {
        previous_state: Some(TaskState::Verifying),
        ..task(
            21,
            TaskState::Failed,
            "checks failed: \"mutants\" did not finish in 45m",
            50 * 60,
        )
    };
    let results = changed(
        results(&overview),
        &["Sort the results"],
        &[("src/search.rs", Some((12, 4)))],
    );
    let results = checked(results, "lint", 0, OnFail::Fail);
    let results = timed_out(results, "mutants", Duration::from_mins(45));
    (overview, results)
}

/// Adds gates without a result to the last run, after those that have one.
pub(crate) fn unfinished(mut results: Results, gates: &[(&str, UnfinishedState)]) -> Results {
    let run = results.details.runs;
    let ended = { results.details.checks.iter() }.filter(|check| check.run == run);
    let prefix = if run == 1 {
        String::new()
    } else {
        format!("run-{run}/")
    };
    let checks = gates.iter().zip(ended.count() + 1..);
    results.details.unfinished_checks = checks
        .map(|(&(name, state), number)| UnfinishedCheck {
            step: format!("{prefix}check-{number}"),
            run,
            name: name.to_owned(),
            state,
        })
        .collect();
    results
}

/// `results` as they are for a run from before Nook recorded the names of its gates.
pub(crate) fn without_names(mut results: Results) -> Results {
    results.details.unfinished_checks.clear();
    results
}

/// Task 17 whose second gate failed, so that the two gates after it did not run.
pub(crate) fn second_gate_failed() -> (TaskOverview, Results) {
    let overview = TaskOverview {
        prompt: Some("Export the customer list as CSV".to_owned()),
        previous_state: Some(TaskState::Verifying),
        ..task(17, TaskState::Failed, "lint: exit code 1", 140)
    };
    let files = [("src/export.rs", Some((48, 3)))];
    let results = changed(results(&overview), &["Export the customer list"], &files);
    let results = checked(results, "format", 0, OnFail::Fail);
    let results = checked(results, "lint", 1, OnFail::Fail);
    let not_run = ["mutants", "coverage"].map(|name| (name, UnfinishedState::DidNotRun));
    (overview, unfinished(results, &not_run))
}

/// Task 19 while its third gate runs, for 1 minute and 20 seconds, and the fourth is
/// still to come.
pub(crate) fn third_gate_runs() -> (TaskOverview, Results) {
    let overview = TaskOverview {
        prompt: Some("Replace the hand-written date parser".to_owned()),
        ..verifying(19, (3, 4, "test"), 140)
    };
    let files = [("src/date.rs", Some((31, 112)))];
    let results = changed(results(&overview), &["Use a library for dates"], &files);
    let results = checked(results, "format", 0, OnFail::Fail);
    let mut results = checked(results, "lint", 0, OnFail::Fail);
    results.details.logs.push(log("check-3", "test", false));
    results.running_gate = Some(RunningGate {
        step: "check-3".to_owned(),
        name: "test".to_owned(),
        since: now() - Duration::from_secs(80),
    });
    let gates = [
        ("test", UnfinishedState::Running),
        ("mutants", UnfinishedState::ToCome),
    ];
    (overview, unfinished(results, &gates))
}

/// Task 21 while its last gate waits for that of task 19 of the project `of`, or of its
/// own project.
pub(crate) fn last_gate_waits(of: Option<&str>) -> (TaskOverview, Results) {
    let overview = TaskOverview {
        prompt: Some("Sort the results by date".to_owned()),
        ..waiting(21, "mutants", of, 140)
    };
    let files = [("src/search.rs", Some((12, 4)))];
    let mut results = changed(results(&overview), &["Sort the results"], &files);
    for name in ["format", "lint", "test"] {
        results = checked(results, name, 0, OnFail::Fail);
    }
    let gates = [("mutants", UnfinishedState::Waiting)];
    (overview, unfinished(results, &gates))
}
