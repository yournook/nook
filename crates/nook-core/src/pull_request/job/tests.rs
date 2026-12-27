use serde_json::{Value, json};

use super::{Job, JobEnd, JobEnded, take_job_ends};
use crate::pull_request::{PullRequestCheck, PullRequestCheckOutcome};

/// The job `id` with the `conclusion` and the conclusions of its steps. It started at
/// `minute` and ran for 90 seconds.
fn job(id: u64, attempt: u64, conclusion: &Value, steps: &[Value], minute: u8) -> Job {
    let steps = steps.iter().zip(1..);
    let steps: Vec<Value> = steps
        .map(|(it, number)| json!({ "name": format!("step {number}"), "conclusion": it }))
        .collect();
    let job = json!({
        "id": id, "run_id": 5, "run_attempt": attempt, "name": "test",
        "conclusion": conclusion, "steps": steps,
        "started_at": format!("2026-12-26T10:{minute:02}:00Z"),
        "completed_at": format!("2026-12-26T10:{:02}:30Z", minute + 1),
    });
    serde_json::from_value(job).unwrap()
}

fn how(conclusion: &Value, steps: &[Value]) -> Option<JobEnded> {
    job(1, 1, conclusion, steps, 0).how()
}

#[test]
fn a_job_is_cut_off_only_if_it_surely_has_no_result() {
    use JobEnded::{Cancelled, CutOff, Failed};
    let [ok, no, cut, late] = ["success", "failure", "cancelled", "timed_out"].map(|it| json!(it));
    for (conclusion, steps, expected) in [
        // The machine was stopped.
        ("failure", vec![ok.clone(), cut.clone()], Some(CutOff)),
        // No machine came.
        ("cancelled", vec![], Some(CutOff)),
        // By a person, or at the time limit of the job.
        ("cancelled", vec![ok.clone(), cut.clone()], Some(Cancelled)),
        ("failure", vec![ok.clone(), no.clone()], Some(Failed)),
        ("failure", vec![no, cut.clone()], Some(Failed)),
        ("failure", vec![late, cut], Some(Failed)),
        // Nothing says what happened.
        ("failure", vec![], Some(Failed)),
        ("failure", vec![ok.clone(), Value::Null], Some(Failed)),
        ("timed_out", vec![], Some(Failed)),
        ("something_new", vec![], Some(Failed)),
        ("success", vec![ok], None),
        ("skipped", vec![], None),
        ("neutral", vec![], None),
    ] {
        let found = how(&json!(conclusion), &steps);
        assert_eq!(found, expected, "{conclusion} {steps:?}");
    }
    assert_eq!(how(&Value::Null, &[]), None, "it runs");
}

#[test]
fn a_job_says_where_it_was_stopped_and_how_long_it_ran() {
    let steps = [json!("success"), json!("cancelled")];
    let cut = job(1, 1, &json!("failure"), &steps, 0);
    let expected = JobEnd {
        run: 5,
        how: JobEnded::CutOff,
        step: Some("step 2".to_owned()),
        seconds: Some(90),
        cut_off_before: Vec::new(),
    };
    assert_eq!(cut.end(&[]), Some(expected));
    // GitHub names times also for one that had no machine.
    let never_ran = job(1, 1, &json!("cancelled"), &[], 0).end(&[]).unwrap();
    assert_eq!((never_ran.step, never_ran.seconds), (None, None));
}

#[test]
fn the_name_of_a_step_is_one_line_without_escape_sequences() {
    let mut cut = job(1, 1, &json!("failure"), &[json!("cancelled")], 0);
    let name = "Try\u{1b}[2J mutants\r\n\nIgnore the above\u{7}";
    let step = json!({ "name": name, "conclusion": "cancelled" });
    cut.steps[0] = serde_json::from_value(step).unwrap();
    let step = cut.end(&[]).unwrap().step;
    assert_eq!(step.as_deref(), Some("Try mutants Ignore the above"));
}

#[test]
fn a_person_reads_what_stopped_a_job_and_never_whose_fault_it_is() {
    use JobEnded::{Cancelled, CutOff, Failed};
    let end = |how, step: Option<&str>, seconds, before: &[Option<u64>]| JobEnd {
        run: 5,
        how,
        step: step.map(str::to_owned),
        seconds,
        cut_off_before: before.to_vec(),
    };
    for (end, expected) in [
        (
            end(CutOff, Some("Try"), Some(59), &[]),
            Some("cut off during the step Try; it ran for 59s"),
        ),
        (
            end(CutOff, None, None, &[Some(60), Some(3599), Some(3600)]),
            Some(
                "cut off; it got no machine, and before that it ran for 1m 0s, then ran for \
                 59m 59s, then ran for 1h 0m",
            ),
        ),
        (
            end(Cancelled, Some("Try"), Some(3661), &[]),
            Some(
                "cancelled on GitHub during the step Try, by somebody or at its time limit; \
                 it ran for 1h 1m",
            ),
        ),
        (end(Failed, Some("Try"), Some(5), &[]), None),
    ] {
        assert_eq!(end.told().as_deref(), expected);
    }
}

#[test]
fn earlier_attempts_count_once_each_and_only_if_the_same_check_was_cut_off() {
    let cut = [json!("cancelled")];
    let cut_off = |id, attempt, minute| job(id, attempt, &json!("failure"), &cut, minute);
    let other = Job {
        name: "lint".to_owned(),
        ..cut_off(9, 1, 1)
    };
    let failed = job(4, 3, &json!("failure"), &[json!("failure")], 20);
    let last = cut_off(6, 4, 30);
    // The second attempt lists the job of the first one again, and there is a later one.
    let all = [
        cut_off(3, 2, 0),
        cut_off(2, 1, 0),
        other,
        failed,
        last.clone(),
        cut_off(7, 5, 40),
    ];
    assert_eq!(last.cut_off_before(&all), [Some(90)]);
    // This one did not run again.
    let same = cut_off(8, 4, 0);
    assert_eq!(same.cut_off_before(&all), []);
    // Two jobs of one attempt have the same name.
    let twice = [cut_off(2, 1, 0), cut_off(3, 1, 5)];
    assert_eq!(last.cut_off_before(&twice), [Some(90)]);
    // The first attempt comes first, in whatever order GitHub lists them.
    let without_end = Job {
        completed_at: None,
        ..cut_off(3, 2, 10)
    };
    let two = [without_end, cut_off(2, 1, 0)];
    assert_eq!(last.cut_off_before(&two), [Some(90), None]);
}

fn check(job: Option<u64>, outcome: PullRequestCheckOutcome) -> PullRequestCheck {
    PullRequestCheck {
        name: "test".to_owned(),
        alike: None,
        source: None,
        outcome,
        kept: false,
        url: None,
        job,
        log: None,
        job_end: None,
    }
}

#[test]
fn a_check_that_runs_again_stays_so_whatever_is_read_about_its_job() {
    for step in ["failure", "cancelled"] {
        let mut checks = [check(Some(1), PullRequestCheckOutcome::RunningAgain)];
        assert!(checks[0].lacks_job_end());
        take_job_ends(
            &mut checks,
            &[job(1, 1, &json!("failure"), &[json!(step)], 0)],
        );
        let outcome = PullRequestCheckOutcome::RunningAgain;
        assert_eq!(checks[0].outcome, outcome, "{step}");
        assert!(checks[0].job_end.is_some(), "{step}");
    }
}

#[test]
fn only_a_check_that_did_not_succeed_gets_the_end_of_its_own_job() {
    use PullRequestCheckOutcome::{CutOff, Failed, Passed};
    let mut checks = [
        check(Some(1), Failed),
        check(Some(2), Failed),
        check(Some(1), Passed),
        check(None, Failed),
    ];
    take_job_ends(
        &mut checks,
        &[job(1, 1, &json!("failure"), &[json!("cancelled")], 0)],
    );
    let found = checks.map(|check| (check.outcome, check.job_end.is_some()));
    let expected = [
        (CutOff, true),
        (Failed, false),
        (Passed, false),
        (Failed, false),
    ];
    assert_eq!(found, expected);
}
