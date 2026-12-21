//! Following the pull requests of the tasks on GitHub until they are merged.
//!
//! GitHub is asked for every open pull request of a project in one request, once per
//! [`INTERVAL`] and after each push. Its request limit is therefore far away, however many
//! tasks there are. A project without an open pull request asks for nothing. While GitHub
//! does not answer, it is asked less and less often, and the last answer stays.
//!
//! Only what changed is recorded. What GitHub says changes no verdict: what of it needs
//! the user is derived from the last answer, see
//! [`problems`](crate::pull_request::problems). Only a merge changes the state of a task,
//! which is then closed.
//!
//! Nothing here is remembered over a restart but what is in the event store, and every
//! step can be done again.

use std::collections::{BTreeMap, HashMap};
use std::fs::{self, DirBuilder, OpenOptions};
use std::io::{self, Write as _};
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

use tokio::task::spawn_blocking;
use tokio::time::sleep;

use super::{Pushing, QueuePause, Scheduler};
use crate::Error;
use crate::bases::{has_commit, is_ancestor};
use crate::branch::base_branch;
use crate::config::load_project;
use crate::error::describe;
use crate::event::{Event, PullRequest};
use crate::git::git;
use crate::project::{ProjectName, Registry};
use crate::pull_request::{
    self, BATCH, GitHub, Mergeability, PullRequestCheckOutcome, PullRequestState,
    PullRequestStatus, PullRequestUnreachable,
};
use crate::store::EventStore;
use crate::task::{Task, TaskId};
use crate::worktree;

/// How often GitHub is asked about the pull requests of a project.
pub(crate) const INTERVAL: Duration = Duration::from_secs(60);

/// The most intervals from one try to the next while GitHub does not answer.
const LONGEST_PAUSE: u32 = 10;

/// Tells the files that are being written apart, because the user can let Nook ask while
/// it asks on its own.
static WRITES: AtomicU64 = AtomicU64::new(0);

/// How often the log of a failed job is asked for. GitHub may have it a little later than
/// the result, or never.
const LOG_TRIES: u32 = 3;

/// The most bytes that are kept of the log of a job. The end says why it failed.
const LOG_LIMIT: usize = 4 * 1024 * 1024;

/// What is known from one round to the next.
#[derive(Debug, Default)]
struct Memory {
    paces: HashMap<ProjectName, Pace>,
    /// How often the log of each job was asked for.
    log_tries: HashMap<(ProjectName, u64), u32>,
}

/// How well GitHub answers about a project.
#[derive(Debug, Default)]
struct Pace {
    last_answer: Option<SystemTime>,
    /// How many rounds in a row failed.
    failures: u32,
    /// How many rounds to leave out.
    pause: u32,
}

/// The project that is asked about, and what that needs.
struct Round<'a> {
    scheduler: &'a Scheduler,
    project: &'a ProjectName,
    /// Any path inside the repository.
    repo: &'a Path,
    store: EventStore,
    log_tries: &'a mut HashMap<(ProjectName, u64), u32>,
}

impl Scheduler {
    /// Follows the pull requests of every project, with `interval` between two rounds.
    /// Never returns.
    pub(crate) async fn follow_pull_requests(self, interval: Duration) {
        let mut memory = Memory::default();
        loop {
            let this = self.clone();
            let round = spawn_blocking(move || {
                this.ask_about_every_project(&mut memory);
                memory
            });
            // A panic is already reported by the panic hook.
            memory = round.await.unwrap_or_default();
            tokio::select! {
                () = sleep(interval) => {}
                () = self.0.pushed.notified() => {
                    for pace in memory.paces.values_mut() {
                        pace.pause = 0;
                    }
                }
            }
        }
    }

    fn ask_about_every_project(&self, memory: &mut Memory) {
        let registry = match Registry::load(&self.0.nook) {
            Ok(registry) => registry,
            Err(error) => {
                tracing::error!(error = describe(&error), "could not read the projects");
                return;
            }
        };
        for project in registry.projects() {
            if !self.0.nook.database(&project.name).exists() {
                continue;
            }
            let pace = memory.paces.entry(project.name.clone()).or_default();
            let asked = self.open_store(&project.name).and_then(|store| {
                let mut round = Round {
                    scheduler: self,
                    project: &project.name,
                    repo: &project.git_dir,
                    store,
                    log_tries: &mut memory.log_tries,
                };
                round.ask(pace)
            });
            if let Err(error) = asked {
                tracing::error!(
                    project = project.name.as_str(),
                    error = describe(&error),
                    "could not follow the pull requests of the project"
                );
            }
        }
    }

    /// Asks GitHub about the pull request of the task `id` now, if it has one that was not
    /// merged. One that was closed can be open again, or its reason may have come later.
    pub(super) fn ask_about(&self, project: &ProjectName, id: TaskId) -> Result<(), Error> {
        let registry = Registry::load(&self.0.nook)?;
        let registered = registry.find_by_name(project)?;
        let store = self.open_store(project)?;
        let task = store.task(id)?;
        let known = task.pull_request_status.as_ref().map(|known| known.state);
        let Some(pull_request) = task.pull_request.clone() else {
            return Ok(());
        };
        if task.state.is_closed() || known == Some(PullRequestState::Merged) {
            return Ok(());
        }
        let Some(repository) = pull_request::repository_with(&pull_request) else {
            return Ok(());
        };
        let github = GitHub {
            environment: &self.0.environment,
            repository: &repository,
        };
        let mut answers = github.status_of(&[pull_request.number])?;
        let Some(answer) = answers.remove(&pull_request.number) else {
            return Ok(());
        };
        let mut round = Round {
            scheduler: self,
            project,
            repo: &registered.git_dir,
            store,
            log_tries: &mut HashMap::new(),
        };
        round.observe(&github, &task, &pull_request, answer)
    }

    /// Closes the task `id` if its `pull_request`, which was merged with the commit
    /// `merged`, has everything of it.
    fn close_merged(
        &self,
        project: &ProjectName,
        id: TaskId,
        pull_request: &PullRequest,
        merged: &str,
    ) -> Result<Option<Task>, Error> {
        let _pushing = Pushing::new(self, project, id)?;
        let (registered, loaded) = load_project(&self.0.nook, project)?;
        let mut store = self.open_store(project)?;
        let place = worktree::Place {
            lock: &self.0.nook.project_lock(project),
            repo: &registered.git_dir,
            index: self.0.nook.task_index(project, id),
            loaded: &loaded,
            base: &base_branch(&registered.git_dir, &loaded.config)?,
        };
        let closed = {
            let _pause = QueuePause::new(self, project);
            if !store.task(id)?.state.is_finished() {
                return Ok(None);
            }
            self.wait_until_over(project, id)?;
            worktree::close_merged(&mut store, &place, id, pull_request, merged)
        };
        self.after_closing(project);
        closed
    }
}

impl Round<'_> {
    fn ask(&mut self, pace: &mut Pace) -> Result<(), Error> {
        let mut open: BTreeMap<String, Vec<(Task, PullRequest)>> = BTreeMap::new();
        for task in self.store.tasks()? {
            let Some(pull_request) = task.pull_request.clone() else {
                continue;
            };
            if task.state.is_closed() {
                continue;
            }
            let known = task.pull_request_status.as_ref();
            match known.map(|known| (known.state, &known.commit)) {
                None | Some((PullRequestState::Open, _)) => {
                    if let Some(repository) = pull_request::repository_with(&pull_request) {
                        let tasks = open.entry(repository).or_default();
                        tasks.push((task, pull_request));
                    }
                }
                // The task ran when it was merged.
                Some((PullRequestState::Merged, merged)) => {
                    self.close(task.id, &pull_request, merged);
                }
                Some((PullRequestState::Closed, _)) => {}
            }
        }
        if open.is_empty() {
            return Ok(());
        }
        if pace.pause > 0 {
            pace.pause -= 1;
            return Ok(());
        }

        let mut has_failed = false;
        for (repository, tasks) in &open {
            let github = GitHub {
                environment: &self.scheduler.0.environment,
                repository,
            };
            for tasks in tasks.chunks(BATCH) {
                let numbers: Vec<u64> = tasks.iter().map(|(_, open)| open.number).collect();
                let mut answers = match github.status_of(&numbers) {
                    Ok(answers) => answers,
                    Err(error) => {
                        has_failed = true;
                        let detail = match error {
                            Error::GitHub { detail } => detail,
                            error => describe(&error),
                        };
                        for (task, pull_request) in tasks {
                            self.lost(task, pull_request, pace, &detail)?;
                        }
                        continue;
                    }
                };
                pace.last_answer = Some(SystemTime::now());
                for (task, pull_request) in tasks {
                    if let Some(answer) = answers.remove(&pull_request.number) {
                        self.observe(&github, task, pull_request, answer)?;
                    } else {
                        let detail = "GitHub does not show this pull request";
                        self.lost(task, pull_request, pace, detail)?;
                    }
                }
            }
        }
        pace.failures = if has_failed { pace.failures + 1 } else { 0 };
        pace.pause = 2_u32.saturating_pow(pace.failures).min(LONGEST_PAUSE) - 1;
        Ok(())
    }

    /// Records that GitHub does not answer about `task`, if that is new. What it said last
    /// stays.
    fn lost(
        &mut self,
        task: &Task,
        pull_request: &PullRequest,
        pace: &Pace,
        detail: &str,
    ) -> Result<(), Error> {
        if task.pull_request_unreachable.is_some() {
            return Ok(());
        }
        tracing::warn!(
            task = %task.id,
            error = detail,
            "GitHub does not answer about a pull request"
        );
        let last_answer = match pace.last_answer {
            Some(time) => time,
            // An earlier daemon heard it.
            None => self.last_recorded(task, |event| {
                matches!(
                    event,
                    Event::PullRequestObserved(_) | Event::PullRequestRecorded(_)
                )
            })?,
        };
        let unreachable = PullRequestUnreachable {
            last_answer,
            detail: detail.to_owned(),
        };
        let event = Event::PullRequestUnreachable(unreachable);
        self.store
            .record_about_pull_request(task.id, pull_request, event)
    }

    /// When the last event of `task` that `is_it` was recorded, or when the task entered
    /// its state if there is none.
    fn last_recorded(
        &self,
        task: &Task,
        is_it: impl Fn(&Event) -> bool,
    ) -> Result<SystemTime, Error> {
        let events = self.store.events(task.id)?;
        let last = events.iter().rev().find(|recorded| is_it(&recorded.event));
        Ok(last.map_or(task.state_since, |recorded| recorded.recorded_at))
    }

    /// Takes in what GitHub said about the pull request of `task`.
    fn observe(
        &mut self,
        github: &GitHub<'_>,
        task: &Task,
        pull_request: &PullRequest,
        mut status: PullRequestStatus,
    ) -> Result<(), Error> {
        let known = task.pull_request_status.as_ref();
        if status.state == PullRequestState::Open && self.is_behind(task, &status, pull_request)? {
            status = status.before_checks(pull_request.commit.clone());
        }
        if let Some(known) = known {
            status = status.after(known);
        }
        if !status.checks_registered {
            let now = SystemTime::now();
            let since = if status.commit == pull_request.commit {
                self.last_recorded(task, |event| matches!(event, Event::PullRequestRecorded(_)))?
            } else {
                self.first_named(task, &status.commit)?.unwrap_or(now)
            };
            status.settle_checks(since, now);
        }
        self.find_conflict(&mut status, known);
        self.keep_logs(github, task.id, &mut status, known);

        if status.state == PullRequestState::Merged {
            // Closed first, so that no client shows a merged task that is open.
            self.close(task.id, pull_request, &status.commit);
        }
        if known == Some(&status) && task.pull_request_unreachable.is_none() {
            return Ok(());
        }
        let event = Event::PullRequestObserved(Box::new(status));
        self.store
            .record_about_pull_request(task.id, pull_request, event)
    }

    /// When GitHub first named `commit` as the last one of the pull request of `task`.
    fn first_named(&self, task: &Task, commit: &str) -> Result<Option<SystemTime>, Error> {
        let events = self.store.events(task.id)?;
        let first = events.iter().find(|recorded| {
            matches!(&recorded.event, Event::PullRequestObserved(status) if status.commit == commit)
        });
        Ok(first.map(|recorded| recorded.recorded_at))
    }

    /// Whether GitHub has not noticed the last push yet, and names a commit that was there
    /// before it. Any other commit is one that Nook did not push.
    ///
    /// Nook never forces a push, so what it pushed has that commit in it, also if GitHub
    /// never named it. Only if somebody else has forced a push, the events have to tell.
    fn is_behind(
        &self,
        task: &Task,
        status: &PullRequestStatus,
        open: &PullRequest,
    ) -> Result<bool, Error> {
        let commit = &status.commit;
        if *commit == open.commit {
            return Ok(false);
        }
        if has_commit(self.repo, commit)? && is_ancestor(self.repo, commit, &open.commit)? {
            return Ok(true);
        }
        let events = self.store.events(task.id)?;
        let was_there = pull_request::was_there_before_the_last_push(&events, commit);
        Ok(was_there)
    }

    /// Finds the files in conflict, and gets the commit that has to be merged, so that the
    /// agent can merge it without asking GitHub.
    fn find_conflict(&self, status: &mut PullRequestStatus, known: Option<&PullRequestStatus>) {
        let head = status.commit.clone();
        let Mergeability::Conflict(conflict) = &mut status.mergeability else {
            return;
        };
        if conflict.files.is_some() {
            return;
        }
        if let Some(PullRequestStatus {
            commit,
            mergeability: Mergeability::Conflict(known),
            ..
        }) = known
            && *commit == head
            && known.base_commit == conflict.base_commit
            && known.files.is_some()
        {
            conflict.files.clone_from(&known.files);
            return;
        }
        let environment = &self.scheduler.0.environment;
        let files = pull_request::fetch(self.repo, environment, &conflict.base_commit)
            .and_then(|()| files_in_conflict(self.repo, &head, &conflict.base_commit));
        match files {
            Ok(files) => conflict.files = Some(files),
            Err(error) => tracing::warn!(
                project = self.project.as_str(),
                error = describe(&error),
                "could not find the files in conflict"
            ),
        }
    }

    /// Keeps the log of every job that failed, next to the logs of the task.
    fn keep_logs(
        &mut self,
        github: &GitHub<'_>,
        id: TaskId,
        status: &mut PullRequestStatus,
        known: Option<&PullRequestStatus>,
    ) {
        let dir = self.scheduler.0.nook.task_logs(self.project, id);
        let dir = dir.join("pull-request");
        for check in &mut status.checks {
            let Some(job) = check.job else { continue };
            if check.outcome != PullRequestCheckOutcome::Failed {
                continue;
            }
            let mut before = known.into_iter().flat_map(|known| &known.checks);
            check.log = before
                .find(|before| before.job == Some(job))
                .and_then(|before| before.log.clone());
            let tries = self
                .log_tries
                .entry((self.project.clone(), job))
                .or_default();
            if check.log.is_some() || *tries >= LOG_TRIES {
                continue;
            }
            *tries += 1;
            let path = dir.join(format!("{job}.log"));
            let kept = github.job_log(job).and_then(|log| {
                keep_log(&path, &log).map_err(|source| {
                    Error::failed(
                        format!("could not write the log {}", path.display()),
                        source,
                    )
                })
            });
            match kept {
                Ok(()) => check.log = Some(path),
                Err(error) => tracing::warn!(
                    task = %id,
                    job,
                    error = describe(&error),
                    "could not get the log of a job"
                ),
            }
        }
    }

    /// Closes a task whose pull request was merged with the commit `merged`. If that fails,
    /// the next round tries again.
    fn close(&self, id: TaskId, pull_request: &PullRequest, merged: &str) {
        let scheduler = self.scheduler;
        let closed = scheduler.close_merged(self.project, id, pull_request, merged);
        match closed {
            Ok(Some(task)) => {
                tracing::info!(task = %id, reason = task.reason, "closed the merged task");
            }
            Ok(None) => {}
            Err(error) => tracing::warn!(
                task = %id,
                error = describe(&error),
                "could not close the merged task"
            ),
        }
    }
}

/// The files that a merge of `base` into `head` leaves in conflict. Changes nothing but
/// the objects of the repository.
fn files_in_conflict(repo: &Path, head: &str, base: &str) -> Result<Vec<String>, Error> {
    let mut merge = git(
        repo,
        [
            "merge-tree",
            "--write-tree",
            "--name-only",
            "--no-messages",
            "-z",
            head,
            base,
        ],
    );
    let output = merge.output()?;
    // It ends with 1 if there is a conflict.
    if !matches!(output.status.code(), Some(0 | 1)) {
        return Err(merge.failure(&output));
    }
    let output = String::from_utf8_lossy(&output.stdout);
    let files = output.split('\0').skip(1).filter(|file| !file.is_empty());
    Ok(files.map(str::to_owned).collect())
}

/// Writes the end of `log` to `path`, which only its owner can read.
fn keep_log(path: &Path, log: &[u8]) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
    }
    let write = WRITES.fetch_add(1, Ordering::Relaxed);
    let partial = path.with_extension(format!("{write}.partial"));
    OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .mode(0o600)
        .open(&partial)?
        .write_all(&log[log.len().saturating_sub(LOG_LIMIT)..])?;
    fs::rename(&partial, path)
}

#[cfg(test)]
mod tests;
