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
use crate::github::{GitHub, name, nullable, unreadable};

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
    #[serde(default, deserialize_with = "crate::github::some_name")]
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
            // A failed one may turn out to be cut off. One that runs again stays so.
            if check.outcome == PullRequestCheckOutcome::Failed {
                check.outcome = end.outcome();
            }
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
    /// Whoever wrote the workflow chose it, and an agent and a terminal get it.
    #[serde(deserialize_with = "name")]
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
            step: step.map(|step| step.name.clone()),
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
mod tests;
