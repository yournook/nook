//! Running the failed checks of a pull request again when the user asks for it, and reading
//! how their jobs ended.
//!
//! See [`crate::pull_request::rerun`] for the order in which this is recorded and asked for.
//! It starts no agent and pushes nothing.

use std::collections::{HashMap, HashSet};
use std::sync::{MutexGuard, PoisonError};

use tokio::task::spawn_blocking;

use super::follow::detail_of;
use super::{Pushing, Scheduler};
use crate::Error;
use crate::error::describe;
use crate::event::{AskedBy, CheckAgain, ChecksNotRunAgain, ChecksRunAgain};
use crate::github::GitHub;
use crate::project::ProjectName;
use crate::pull_request::rerun::{is_refusal, runs_of};
use crate::pull_request::{
    Job, PullRequestCheck, PullRequestCheckOutcome, PullRequestStatus, RerunAnswer,
    no_open_pull_request, repository_with, take_job_ends,
};
use crate::store::EventStore;
use crate::task::{Task, TaskId};

/// How often the end of a job is asked for while its pull request is followed.
const TRIES: u32 = 3;

/// What is known about reading how jobs ended.
#[derive(Debug, Default)]
pub(super) struct Reading {
    /// The tasks whose jobs are read now.
    tasks: HashSet<(ProjectName, TaskId)>,
    /// How often each job was asked for in vain, see [`asked_as`].
    tries: HashMap<Asked, u32>,
}

/// A job of a project, and whether its check runs again. A job that still runs has not ended,
/// and that says nothing about it once it has failed.
type Asked = (ProjectName, u64, bool);

/// What the tries to read the end of the job of `check` count for, if it is a job.
fn asked_as(project: &ProjectName, check: &PullRequestCheck) -> Option<Asked> {
    let runs_again = check.outcome == PullRequestCheckOutcome::RunningAgain;
    Some((project.clone(), check.job?, runs_again))
}

impl Scheduler {
    /// Asks GitHub to run the checks of the pull request of a task again that did not
    /// succeed. The task then waits for them as after a push.
    ///
    /// # Errors
    ///
    /// Fails and changes nothing if [`Task::checks_to_run_again`] does, if a run has not
    /// ended, if the task is being pushed, and if GitHub cannot be asked or refuses all of
    /// it. Fails too if GitHub does not say whether it runs them. The task waits for them
    /// then.
    pub async fn rerun_ci(&self, project: ProjectName, id: TaskId) -> Result<RerunAnswer, Error> {
        self.blocking(move |this| {
            this.ask_for_status(&project, id)?;
            let unread = this.read_job_ends(&project, id).err();
            let answer = {
                let _pushing = Pushing::new(this, &project, id)?;
                this.ask_to_run_again(&project, id, unread)
            };
            this.0.pushed.notify_one();
            answer
        })
        .await
    }

    /// `unread` is why the jobs of some checks could not be read.
    fn ask_to_run_again(
        &self,
        project: &ProjectName,
        id: TaskId,
        unread: Option<Error>,
    ) -> Result<RerunAnswer, Error> {
        let mut store = self.open_store(project)?;
        let task = store.task(id)?;
        let mut checks = Vec::new();
        let mut unknown = Vec::new();
        for check in task.checks_to_run_again()? {
            match check.job.zip(check.job_end.as_ref()) {
                Some((job, end)) => checks.push(CheckAgain {
                    name: check.name.clone(),
                    job,
                    run: end.run,
                    was_cut_off: check.outcome == PullRequestCheckOutcome::CutOff,
                }),
                None => unknown.push(check.name.clone()),
            }
        }
        if checks.is_empty() {
            let why = unread.map_or_default(|error| format!(": {}", detail_of(error)));
            return Err(Error::other(format!(
                "GitHub does not say which run these checks belong to, so none runs again: {}{why}",
                unknown.join(", ")
            )));
        }
        let open = task.pull_request.as_ref();
        let open = open.ok_or_else(|| no_open_pull_request(id))?;
        let repository = repository_with(open).ok_or_else(|| no_open_pull_request(id))?;
        let github = self.github_at(&repository);
        let runs = runs_of(&checks);
        for &run in &runs {
            if !github.has_ended(run)? {
                return Err(Error::other(format!(
                    "a run of pull request #{} has not ended, and GitHub runs its checks again \
                     only then; try again once it has",
                    open.number
                )));
            }
        }

        let asked = ChecksRunAgain {
            commit: open.commit.clone(),
            by: AskedBy::User,
            checks: checks.clone(),
        };
        if !store.record_checks_run_again(&task, asked)? {
            return Err(Error::other(format!(
                "something else became known about task {id} meanwhile, so nothing runs again; \
                 look at it again"
            )));
        }
        let mut refused = Vec::new();
        let mut why = Vec::new();
        let mut lost = None;
        for &run in &runs {
            match github.rerun_failed_jobs(run) {
                Ok(()) => {}
                Err(error) if is_refusal(&error) => {
                    refused.push(run);
                    why.push(detail_of(error));
                }
                Err(error) => lost = Some(detail_of(error)),
            }
        }
        why.dedup();
        let why = why.join("; ");
        if !refused.is_empty() {
            let event = ChecksNotRunAgain {
                runs: refused.clone(),
                why: why.clone(),
            };
            // What GitHub said is told anyway. The old result counts again a little later.
            if let Err(error) = store.record_checks_not_run_again(id, event) {
                tracing::error!(
                    task = %id,
                    error = describe(&error),
                    "could not record that GitHub refused to run checks again"
                );
            }
        }
        if let Some(detail) = lost {
            return Err(Error::other(format!(
                "GitHub did not say whether it runs the checks again: {detail}; look at the task \
                 in two minutes, when Nook knows whether they run"
            )));
        }
        if refused.len() == runs.len() {
            return Err(Error::other(format!(
                "GitHub did not run the checks again: {why}"
            )));
        }
        tracing::info!(task = %id, number = open.number, "ran the failed checks again");
        let again = checks.iter().filter(|check| !refused.contains(&check.run));
        Ok(RerunAnswer {
            checks: again.map(|check| check.name.clone()).collect(),
            elsewhere: task.checks_elsewhere(),
            unknown,
            refused: (!refused.is_empty()).then_some(why),
        })
    }

    /// Reads how the jobs of the checks of a task ended that did not succeed, and records
    /// it. Asks GitHub for nothing that is known already.
    pub(super) fn read_job_ends(&self, project: &ProjectName, id: TaskId) -> Result<(), Error> {
        let mut store = self.open_store(project)?;
        let task = store.task(id)?;
        let (Some(open), Some(status)) = (&task.pull_request, &task.pull_request_status) else {
            return Ok(());
        };
        let Some(repository) = repository_with(open) else {
            return Ok(());
        };
        let github = self.github_at(&repository);
        let mut status = status.clone();
        let mut found = Vec::new();
        let mut failed = None;
        let checks = status.checks.iter();
        let mut jobs: Vec<Asked> = checks
            .filter_map(|check| asked_as(project, check))
            .collect();
        // One that cannot be read must not keep the others from it.
        jobs.sort_by_cached_key(|key| self.job_ends().tries.get(key).copied());
        // Each answer has all jobs of a run, so there is one request for each run.
        for key in jobs {
            let job = key.1;
            let lacks_end = |status: &PullRequestStatus| {
                let mut checks = status.checks.iter();
                checks.any(|check| check.job == Some(job) && check.lacks_job_end())
            };
            if !lacks_end(&status) {
                continue;
            }
            match github.jobs_beside(job) {
                Ok(jobs) => {
                    take_job_ends(&mut status.checks, &jobs);
                    found.push(jobs);
                }
                Err(error) => failed = Some(error),
            }
            if lacks_end(&status) {
                *self.job_ends().tries.entry(key).or_default() += 1;
            }
            // Asking for the next one would wait as long. That is for the next round.
            if failed.is_some() {
                break;
            }
        }
        while !record_job_ends(&mut store, id, &found)? {}
        failed.map_or(Ok(()), Err)
    }

    /// Does [`Self::read_job_ends`] beside everything else, so that a slow answer holds up
    /// nothing. It gives up on a job after [`TRIES`].
    pub(super) fn read_job_ends_later(
        &self,
        project: &ProjectName,
        id: TaskId,
    ) -> Result<(), Error> {
        let task = self.open_store(project)?.task(id)?;
        let key = (project.clone(), id);
        {
            let mut reading = self.job_ends();
            if !lacks_an_end(&reading, project, &task) || !reading.tasks.insert(key.clone()) {
                return Ok(());
            }
        }
        let this = self.clone();
        spawn_blocking(move || {
            let _reading = OneReads {
                scheduler: &this,
                key: &key,
            };
            if let Err(error) = this.read_job_ends(&key.0, key.1) {
                tracing::warn!(
                    task = %key.1,
                    error = describe(&error),
                    "could not read how the jobs of a pull request ended"
                );
            }
        });
        Ok(())
    }

    /// Whether the jobs of a task are read now.
    #[cfg(test)]
    pub(super) fn reads_job_ends(&self) -> bool {
        !self.job_ends().tasks.is_empty()
    }

    fn github_at<'a>(&'a self, repository: &'a str) -> GitHub<'a> {
        GitHub {
            environment: &self.0.environment,
            repository,
        }
    }

    fn job_ends(&self) -> MutexGuard<'_, Reading> {
        let lock = self.0.job_ends.lock();
        lock.unwrap_or_else(PoisonError::into_inner)
    }
}

/// Lets the jobs of a task be read again once it is dropped, also after a panic.
struct OneReads<'a> {
    scheduler: &'a Scheduler,
    key: &'a (ProjectName, TaskId),
}

impl Drop for OneReads<'_> {
    fn drop(&mut self) {
        self.scheduler.job_ends().tasks.remove(self.key);
    }
}

/// Puts what the jobs of each of the `runs` say into what is known now about the checks of the
/// task `id`, which can be more than when GitHub was asked. Returns `false` if it has to be
/// tried again, because something else became known at this moment.
fn record_job_ends(store: &mut EventStore, id: TaskId, runs: &[Vec<Job>]) -> Result<bool, Error> {
    let task = store.task(id)?;
    let Some(mut status) = task.pull_request_status.clone() else {
        return Ok(true);
    };
    for jobs in runs {
        take_job_ends(&mut status.checks, jobs);
    }
    if task.pull_request_status.as_ref() == Some(&status) {
        return Ok(true);
    }
    store.record_pull_request_status(&task, status, || true)
}

/// Whether the end of a job of `task` is not known and may still be asked for.
fn lacks_an_end(reading: &Reading, project: &ProjectName, task: &Task) -> bool {
    let checks = { task.pull_request_status.iter() }.flat_map(|status| &status.checks);
    let mut jobs = checks
        .filter(|check| check.lacks_job_end())
        .filter_map(|check| asked_as(project, check));
    jobs.any(|key| {
        let tries = reading.tries.get(&key);
        tries.is_none_or(|&tries| tries < TRIES)
    })
}
