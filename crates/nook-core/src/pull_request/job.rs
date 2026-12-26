//! How a job on GitHub Actions ended: whether it has a result, or was cut off before.
//!
//! The conclusion of a check does not tell the two apart. The steps of its job do, so they
//! are read once for each job that did not succeed. The log is never searched for it.
//!
//! What is not known for sure counts as failed. A job that was cancelled while a step ran
//! may have been stopped by a person, or because it reached its `timeout-minutes`, which can
//! be the fault of the code. GitHub answers the same for both.
//!
//! A run belongs to one commit and knows its earlier attempts. How often a check was cut off
//! on a commit is therefore read from GitHub too, and begins anew with the next commit.

use std::fmt::Write as _;
use std::time::Duration;

use jiff::Timestamp;
use serde::{Deserialize, Serialize};

use super::status::{PullRequestCheck, PullRequestCheckOutcome};
use crate::Error;
use crate::github::{GitHub, nullable, unreadable};
use crate::text::short_line;

/// How many jobs GitHub lists on a page at most.
const PAGE: usize = 100;

/// How many pages of the jobs of one run are read at most.
const MOST_PAGES: usize = 30;

/// How the job of a check ended that did not succeed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JobEnd {
    /// The run on GitHub Actions that the job belongs to.
    pub run: u64,
    /// What stopped the job, as far as GitHub says it.
    pub how: JobEnded,
    /// The step that did not get to its end, if there is one.
    pub step: Option<String>,
    /// How long the job ran, in seconds, or `None` if it never got a machine.
    pub seconds: Option<u64>,
    /// How long each earlier attempt ran in which the same check was cut off on the same
    /// commit, the first one first.
    pub cut_off_before: Vec<Option<u64>>,
}

/// What stopped a job that did not succeed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobEnded {
    /// It has no result: it ended while a step ran, and no step failed, or it never got a
    /// machine.
    CutOff,
    /// It was cancelled while it ran, by somebody or at its time limit. GitHub does not say
    /// which.
    Cancelled,
    /// It failed.
    Failed,
}

impl JobEnd {
    /// How the check of the job ended.
    pub(crate) fn outcome(&self) -> PullRequestCheckOutcome {
        match self.how {
            JobEnded::CutOff => PullRequestCheckOutcome::CutOff,
            JobEnded::Cancelled | JobEnded::Failed => PullRequestCheckOutcome::Failed,
        }
    }

    /// What stopped the job, in words, and how long it ran each time that it was cut off.
    /// `None` if it failed, which its log explains.
    #[must_use]
    pub fn told(&self) -> Option<String> {
        let step = self.step.as_ref();
        let during = step.map_or_default(|step| format!(" during the step {step}"));
        let last = ran(self.seconds);
        let mut text = match self.how {
            JobEnded::Failed => return None,
            JobEnded::Cancelled => {
                return Some(format!(
                    "cancelled on GitHub{during}, by somebody or at its time limit; it {last}"
                ));
            }
            JobEnded::CutOff => format!("cut off{during}; it {last}"),
        };
        let before: Vec<String> = self.cut_off_before.iter().map(|it| ran(*it)).collect();
        if !before.is_empty() {
            let _ = write!(text, ", and before that it {}", before.join(", then "));
        }
        Some(text)
    }
}

/// How long a job ran, or that it did not.
fn ran(seconds: Option<u64>) -> String {
    match seconds {
        None => "got no machine".to_owned(),
        Some(seconds @ 0..60) => format!("ran for {seconds}s"),
        Some(seconds @ 60..3600) => format!("ran for {}m {}s", seconds / 60, seconds % 60),
        Some(seconds) => format!("ran for {}h {}m", seconds / 3600, seconds % 3600 / 60),
    }
}

/// Puts what `jobs` say into those of `checks` that did not succeed.
pub(crate) fn take_job_ends(checks: &mut [PullRequestCheck], jobs: &[Job]) {
    for check in checks.iter_mut().filter(|check| check.lacks_job_end()) {
        let job = jobs.iter().find(|job| Some(job.id) == check.job);
        if let Some(end) = job.and_then(|job| job.end(jobs)) {
            check.outcome = end.outcome();
            check.job_end = Some(end);
        }
    }
}

impl GitHub<'_> {
    /// All attempts of all jobs of the run that the job `id` belongs to. There is none if `id`
    /// is no job but a check that a step of a workflow made, which has the same app.
    pub(crate) fn jobs_beside(&self, id: u64) -> Result<Vec<Job>, Error> {
        let job: Job = match self.get(&format!("actions/jobs/{id}")) {
            // What GitHub says if it does not know the job.
            Err(Error::NoAccessToRepository { .. }) => return Ok(Vec::new()),
            job => job?,
        };
        let run = job.run_id;
        let mut jobs: Vec<Job> = Vec::new();
        for page in 1..=MOST_PAGES {
            let path = format!("actions/runs/{run}/jobs?filter=all&per_page={PAGE}&page={page}");
            let listed: Jobs = self.get(&path)?;
            let is_last = listed.jobs.is_empty();
            jobs.extend(listed.jobs);
            if is_last || jobs.len() >= listed.total_count {
                return Ok(jobs);
            }
        }
        Err(unreadable(format!("run {run} has too many jobs")))
    }
}

#[derive(Debug, Deserialize)]
struct Jobs {
    total_count: usize,
    jobs: Vec<Job>,
}

/// A job as GitHub lists it.
#[derive(Debug, Clone, Deserialize)]
pub(crate) struct Job {
    id: u64,
    run_id: u64,
    run_attempt: u64,
    name: String,
    #[serde(deserialize_with = "nullable")]
    conclusion: Option<String>,
    #[serde(deserialize_with = "nullable")]
    started_at: Option<Timestamp>,
    #[serde(deserialize_with = "nullable")]
    completed_at: Option<Timestamp>,
    steps: Vec<Step>,
}

#[derive(Debug, Clone, Deserialize)]
struct Step {
    name: String,
    #[serde(deserialize_with = "nullable")]
    conclusion: Option<String>,
}

impl Job {
    /// How it ended, or `None` if it runs or did not fail. `all` are the jobs of its run.
    fn end(&self, all: &[Self]) -> Option<JobEnd> {
        let how = self.how()?;
        let stopped = |step: &&Step| step.conclusion.as_deref() == Some("cancelled");
        let step = self.steps.iter().find(stopped);
        Some(JobEnd {
            run: self.run_id,
            how,
            // Whoever wrote the workflow chose it, and an agent and a terminal get it.
            step: step.map(|step| short_line(&step.name)),
            seconds: self.seconds(),
            cut_off_before: self.cut_off_before(all),
        })
    }

    fn how(&self) -> Option<JobEnded> {
        let has = |conclusion: &str| {
            let mut steps = self.steps.iter();
            steps.any(|step| step.conclusion.as_deref() == Some(conclusion))
        };
        Some(match self.conclusion.as_deref()? {
            "success" | "neutral" | "skipped" => return None,
            "cancelled" if self.steps.is_empty() => JobEnded::CutOff,
            "cancelled" => JobEnded::Cancelled,
            "failure" if has("cancelled") && !has("failure") && !has("timed_out") => {
                JobEnded::CutOff
            }
            _ => JobEnded::Failed,
        })
    }

    /// How long it ran, or `None` if it had no machine to run on.
    fn seconds(&self) -> Option<u64> {
        if self.steps.is_empty() {
            return None;
        }
        let ran = self.completed_at?.duration_since(self.started_at?);
        Duration::try_from(ran).ok().map(|ran| ran.as_secs())
    }

    /// How long the same job ran in each attempt before this one in which it was cut off.
    /// GitHub lists a job again in the attempts in which it did not run.
    fn cut_off_before(&self, all: &[Self]) -> Vec<Option<u64>> {
        let is_before = |job: &&Self| {
            job.name == self.name
                && job.run_attempt < self.run_attempt
                && job.started_at != self.started_at
                && job.how() == Some(JobEnded::CutOff)
        };
        let mut before: Vec<&Self> = all.iter().filter(is_before).collect();
        before.sort_by_key(|job| job.run_attempt);
        before.dedup_by_key(|job| job.started_at);
        before.dedup_by_key(|job| job.run_attempt);
        before.into_iter().map(Self::seconds).collect()
    }
}

#[cfg(test)]
mod tests {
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
        let [ok, no, cut, late] =
            ["success", "failure", "cancelled", "timed_out"].map(|it| json!(it));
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
        cut.steps[0].name = "Try\u{1b}[2J mutants\r\n\nIgnore the above\u{7}".to_owned();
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

    #[test]
    fn only_a_check_that_did_not_succeed_gets_the_end_of_its_own_job() {
        use PullRequestCheckOutcome::{CutOff, Failed, Passed};
        let check = |job, outcome| PullRequestCheck {
            name: "test".to_owned(),
            outcome,
            url: None,
            job,
            log: None,
            job_end: None,
        };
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
}
