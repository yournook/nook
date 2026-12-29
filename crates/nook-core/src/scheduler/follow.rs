//! Following the pull requests of the tasks on GitHub until they are merged.
//!
//! GitHub is asked for every open pull request of a project, and for every closed one that
//! nobody has decided about, in one request, once per [`INTERVAL`] and after each push. Its
//! request limit is therefore far away, however many tasks there are. While GitHub does not
//! answer, it is asked less and less often, and the last answer stays. The same request asks for
//! the [`issues`] of a project that wants them, which become tasks by their [`label`], and whose
//! labels also give the tasks their [`priority`]. A project without them and without such a pull
//! request asks for nothing.
//!
//! Only what changed is recorded. What GitHub says changes no verdict: what of it needs
//! the user is derived from the last answer, see
//! [`problems`](crate::pull_request::problems). Only a merge and [a rule](closing) about a
//! closed pull request change the state of a task, which is then closed.
//!
//! Nothing here is remembered over a restart but what is in the event store, and every
//! step can be done again.

mod answers;
mod blockers;
mod closing;
mod issues;
mod label;
mod not_closed;
mod priority;
mod put_off;

use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::time::{Duration, SystemTime};
use std::{fs, io};

use tokio::task::spawn_blocking;
use tokio::time::sleep;

pub(super) use self::answers::Questions;
use self::answers::{Answer, Question};
pub(super) use self::blockers::{ask_for, was_given_up};
use self::closing::{ToFollow, Waiting};
use self::issues::Reading;
pub(crate) use self::not_closed::Unclosed;
pub(crate) use self::put_off::PutOffs;
use super::{Pushing, QueuePause, Scheduler};
use crate::Error;
use crate::bases::{has_commit, is_ancestor};
use crate::config::{IssueLabels, load_project};
use crate::error::describe;
use crate::event::{Event, PullRequest};
use crate::github::{GitHub, line};
use crate::private;
use crate::project::{ProjectName, Registry};
use crate::pull_request::closing::{self as rules, Asked};
use crate::pull_request::merged::{Merged, unknown};
use crate::pull_request::rerun::Reruns;
use crate::pull_request::{
    self, BATCH, Mergeability, PullRequestCheckOutcome, PullRequestState, PullRequestStatus,
    PullRequestUnreachable,
};
use crate::start::merge;
use crate::store::EventStore;
use crate::task::{Task, TaskId};
use crate::text::plain;
use crate::worktree::{self, Ended, Outcome};

/// How often GitHub is asked about the pull requests and the issues of a project.
pub(crate) const INTERVAL: Duration = Duration::from_secs(60);

/// The most intervals from one try to the next while GitHub does not answer.
pub(super) const LONGEST_PAUSE: u32 = 10;

/// How often the log of a failed job is asked for. GitHub may have it a little later than
/// the result, or never.
const LOG_TRIES: u32 = 3;

/// The most bytes that are kept of the log of a job. The end says why it failed.
const LOG_LIMIT: usize = 4 * 1024 * 1024;

/// What is known from one round to the next.
#[derive(Debug, Default)]
struct Memory {
    paces: HashMap<ProjectName, Pace>,
    /// How often the log of each job was asked for, apart while its check runs again. A job
    /// that still runs has none, and that says nothing about it once it has failed.
    log_tries: HashMap<(ProjectName, u64, bool), u32>,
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
    log_tries: &'a mut HashMap<(ProjectName, u64, bool), u32>,
    to_follow: Vec<ToFollow>,
}

/// The tasks with a pull request in one repository.
#[derive(Default)]
struct Followed {
    open: Vec<(Task, PullRequest)>,
    closed: Vec<Waiting>,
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
            // Reading the settings takes a while, and a first task that comes meanwhile is
            // for the next round.
            let Some(has_database) = self.look_for_database(&project.name) else {
                continue;
            };
            let loaded = load_project(&self.0.nook, &project.name);
            let labels = loaded.map(|(_, loaded)| {
                let config = loaded.config;
                config.reads_issues.then_some(config.issue_labels)
            });
            // Without a task, only the issues are a reason to have a database.
            if !has_database && !matches!(labels, Ok(Some(_))) {
                continue;
            }
            let pace = memory.paces.entry(project.name.clone()).or_default();
            // One that was there and is not anymore went with its project, which gets no other one.
            let store = if has_database {
                self.open_store(&project.name)
            } else {
                self.0.stores.create(&project.name)
            };
            let asked = store.and_then(|store| {
                let mut round = Round {
                    scheduler: self,
                    project: &project.name,
                    repo: &project.git_dir,
                    store,
                    log_tries: &mut memory.log_tries,
                    to_follow: Vec::new(),
                };
                round.ask(pace, labels)?;
                round.follow_one();
                round.start_queued_by_nook()
            });
            if let Err(error) = asked {
                tracing::error!(
                    project = project.name.as_str(),
                    error = describe(&error),
                    "could not follow the pull requests and the issues of the project"
                );
            }
        }
    }

    /// Asks GitHub about the pull request of the task `id` now, if it has one that was not
    /// merged. One that was closed can be open again, or its reason may have come later.
    ///
    /// What is recorded then is this answer, or one that was asked for later. So the caller
    /// can decide by it.
    pub(super) fn ask_about(&self, project: &ProjectName, id: TaskId) -> Result<(), Error> {
        self.ask_for_status(project, id)?;
        // A check is one that failed as long as nothing says more about its job.
        if let Err(error) = self.read_job_ends(project, id) {
            tracing::warn!(
                task = %id,
                error = describe(&error),
                "could not read how the jobs of a pull request ended"
            );
        }
        Ok(())
    }

    /// Does [`Self::ask_about`] without the jobs of the checks.
    pub(super) fn ask_for_status(&self, project: &ProjectName, id: TaskId) -> Result<(), Error> {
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
        let to = self.new_question();
        let mut answers = github.status_of(&[pull_request.number])?;
        let Some(status) = answers.remove(&pull_request.number) else {
            return Ok(());
        };
        let mut round = Round {
            scheduler: self,
            project,
            repo: &registered.git_dir,
            store,
            log_tries: &mut HashMap::new(),
            to_follow: Vec::new(),
        };
        round.observe(&github, id, &pull_request, &Answer { to, status })
    }

    /// Closes the task `id` if its `pull_request`, which was merged with the commit
    /// `merged`, has everything of it. The new `status` is recorded with that. `_pushing` keeps the
    /// task from being pushed until this is over.
    pub(super) fn close_merged(
        &self,
        _pushing: &Pushing<'_>,
        project: &ProjectName,
        id: TaskId,
        pull_request: &PullRequest,
        merged: &str,
        status: Option<PullRequestStatus>,
    ) -> Result<Option<Ended<Outcome>>, Error> {
        let (registered, loaded) = load_project(&self.0.nook, project)?;
        let mut store = self.open_store(project)?;
        let task = store.task(id)?;
        if worktree::may_close_merged(&task, pull_request) {
            let (repo, history) = (&registered.git_dir, store.history(id)?);
            let known = Merged::new(repo, (&task, &history), pull_request)?;
            // Somebody can have pushed after the commit of the task, from another clone. Only what was
            // merged says then whether it has that commit too. GitHub can take a while, so this
            // comes before `closing`, which keeps the queue from going on. If the task gets another
            // commit meanwhile, what is missing is an error, and a later try gets it.
            if known.is_some_and(|known| known.needs_what_was_merged()) {
                pull_request::fetch(repo, &self.0.environment, merged)
                    .map_err(|error| unknown(pull_request, error))?;
            }
        }
        let closed = self.closing(project, id, &loaded, |teardown| {
            let place = worktree::Place {
                lock: &self.0.nook.project_lock(project),
                repo: &registered.git_dir,
                index: self.0.nook.task_index(project, id),
                loaded: &loaded,
                teardown,
            };
            if !store.task(id)?.state.is_finished() {
                return Ok(None);
            }
            self.wait_until_over(project, id)?;
            worktree::close_merged(&mut store, &place, id, pull_request, merged, status)
        });
        self.after_closing(project, matches!(closed, Ok(Some(_))));
        closed
    }
}

impl Round<'_> {
    /// The tasks to ask about, by the repository of their pull requests. Closes the merged ones.
    fn followed(&self) -> Result<BTreeMap<String, Followed>, Error> {
        let mut followed: BTreeMap<String, Followed> = BTreeMap::new();
        // Before the tasks are read, because a task can become known as merged at any moment.
        let mut closed = self.scheduler.tried_to_close(self.project);
        for task in self.store.tasks()? {
            let Some(pull_request) = task.pull_request.clone() else {
                continue;
            };
            if task.state.is_closed() {
                continue;
            }
            closed.retain(|id| *id != task.id);
            let known = task.pull_request_status.as_ref();
            match known.map(|known| (known.state, &known.commit)) {
                Some((PullRequestState::Closed, _)) => {
                    if let Some(asked) = Asked::of(&task)
                        && let Some(repository) = pull_request::repository_with(&pull_request)
                    {
                        let waiting = Waiting {
                            task,
                            pull_request,
                            asked,
                        };
                        followed.entry(repository).or_default().closed.push(waiting);
                    }
                }
                None | Some((PullRequestState::Open, _)) => {
                    if let Some(repository) = pull_request::repository_with(&pull_request) {
                        let tasks = followed.entry(repository).or_default();
                        tasks.open.push((task, pull_request));
                    }
                }
                // The task ran when it was merged, or it could not be closed.
                Some((PullRequestState::Merged, merged)) => {
                    if self.scheduler.is_due_to_close(self.project, &task) {
                        self.close(&task, &pull_request, merged, None);
                    }
                }
            }
        }
        self.scheduler.forget_unclosed(self.project, &closed);
        Ok(followed)
    }

    /// Asks about the open pull requests, the closed ones that nobody has decided about, and the
    /// issues with the `labels`, the setting of the project.
    fn ask(
        &mut self,
        pace: &mut Pace,
        labels: Result<Option<IssueLabels>, Error>,
    ) -> Result<(), Error> {
        let last_answer = pace.last_answer;
        self.record_refusals();
        let mut followed = self.followed()?;
        self.forget_put_offs(followed.values().flat_map(|tasks| &tasks.closed));
        let _alone = self.scheduler.follow_issues_alone();
        let mut reading = self.start_reading(labels)?;
        if followed.is_empty() && reading.is_none() {
            return Ok(());
        }
        if pace.pause > 0 {
            pace.pause -= 1;
            return Ok(());
        }

        if let Some(Reading { repository, .. }) = &reading
            && !followed.keys().any(|known| is_same(known, repository))
        {
            followed.insert(repository.clone(), Followed::default());
        }
        let mut has_failed = false;
        for (repository, tasks) in &followed {
            let github = GitHub {
                environment: &self.scheduler.0.environment,
                repository,
            };
            let mut reading =
                { reading.as_mut() }.filter(|reading| is_same(&reading.repository, repository));
            let mut open_chunks = tasks.open.chunks(BATCH);
            let mut closed_chunks = tasks.closed.chunks(BATCH);
            loop {
                let open = open_chunks.next().unwrap_or_default();
                let numbers: Vec<u64> = open.iter().map(|(_, open)| open.number).collect();
                let closed = closed_chunks.next().unwrap_or_default();
                let asked: Vec<Asked> = closed.iter().map(|closed| closed.asked).collect();
                let mut parts = reading.as_ref().map_or_default(|reading| reading.parts());
                let asks_for_issues = !parts.is_empty();
                if !numbers.is_empty() {
                    parts.push(pull_request::statuses(&numbers));
                }
                // In a part of its own, so that what is wrong with a closed one is no reason to
                // know nothing of an open one.
                if !asked.is_empty() {
                    parts.push(rules::ask(&asked));
                }
                if parts.is_empty() {
                    break;
                }
                let question = self.scheduler.new_question();
                let mut answers = github.ask(&parts).map_err(detail_of);
                has_failed |= answers.is_err();
                if asks_for_issues && let Some(reading) = &mut reading {
                    match &mut answers {
                        Ok(answers) => reading.take(answers),
                        Err(detail) => reading.fail(detail.clone()),
                    }
                }
                let mut answers = answers.as_mut().map_err(|detail| detail.clone());
                if !numbers.is_empty() {
                    let statuses = answers.as_mut().map_err(|detail| detail.clone());
                    let statuses = statuses.and_then(|answers| {
                        pull_request::read_statuses(answers, &numbers).map_err(detail_of)
                    });
                    match &statuses {
                        Ok(_) => pace.last_answer = Some(SystemTime::now()),
                        Err(_) => has_failed = true,
                    }
                    self.take_statuses(&github, open, question, statuses, last_answer)?;
                }
                if !asked.is_empty() {
                    let heard =
                        answers.and_then(|answers| rules::read(answers, &asked).map_err(detail_of));
                    if heard.is_ok() {
                        pace.last_answer = Some(SystemTime::now());
                    }
                    self.follow_closed(closed, question, heard, last_answer)?;
                }
            }
        }
        if let Some(reading) = &mut reading {
            has_failed |= reading.has_failed();
            self.finish(reading)?;
        }
        pace.failures = if has_failed { pace.failures + 1 } else { 0 };
        pace.pause = 2_u32.saturating_pow(pace.failures).min(LONGEST_PAUSE) - 1;
        Ok(())
    }

    /// Takes in what GitHub said to `question` about the pull requests of `tasks`, or why it
    /// said nothing.
    fn take_statuses(
        &mut self,
        github: &GitHub<'_>,
        tasks: &[(Task, PullRequest)],
        question: Question,
        statuses: Result<HashMap<u64, PullRequestStatus>, String>,
        last_answer: Option<SystemTime>,
    ) -> Result<(), Error> {
        let mut statuses = match statuses {
            Ok(statuses) => statuses,
            Err(detail) => {
                for (task, pull_request) in tasks {
                    self.lost(task, pull_request, last_answer, &detail)?;
                }
                return Ok(());
            }
        };
        for (task, pull_request) in tasks {
            if let Some(status) = statuses.remove(&pull_request.number) {
                let to = question;
                self.observe(github, task.id, pull_request, &Answer { to, status })?;
                self.scheduler.read_job_ends_later(self.project, task.id)?;
            } else {
                let detail = "GitHub does not show this pull request";
                self.lost(task, pull_request, last_answer, detail)?;
            }
        }
        Ok(())
    }

    /// Records that GitHub does not answer about `task`, if that is new. What it said last
    /// stays. Before this round, `last_answer` was its last one, if this daemon heard one.
    fn lost(
        &mut self,
        task: &Task,
        pull_request: &PullRequest,
        last_answer: Option<SystemTime>,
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
        let last_answer = match last_answer {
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

    /// Takes in what GitHub said about the `pull_request` of the task `id`. Something else can
    /// become known about it at any moment. Then the same answer is worked out anew from that.
    fn observe(
        &mut self,
        github: &GitHub<'_>,
        id: TaskId,
        pull_request: &PullRequest,
        answer: &Answer,
    ) -> Result<(), Error> {
        loop {
            let task = self.store.task(id)?;
            // It was asked before a push, or before the task was closed.
            if task.pull_request.as_ref() != Some(pull_request) || task.state.is_closed() {
                return Ok(());
            }
            let status = self.work_out(github, &task, pull_request, answer.status.clone())?;
            if self.take_in(&task, pull_request, status, answer.to)? {
                return Ok(());
            }
        }
    }

    /// Adds to `status`, which GitHub said, what is known about the pull request of `task`.
    fn work_out(
        &mut self,
        github: &GitHub<'_>,
        task: &Task,
        pull_request: &PullRequest,
        mut status: PullRequestStatus,
    ) -> Result<PullRequestStatus, Error> {
        let known = task.pull_request_status.as_ref();
        if status.state == PullRequestState::Open && self.is_behind(task, &status, pull_request)? {
            status = status.before_checks(pull_request.commit.clone());
        }
        if let Some(known) = known {
            status = status.after(known);
            if status.may_follow_reruns(known) {
                let reruns = Reruns::on(&status.commit, &self.store.events(task.id)?);
                status.follow_reruns(known, &reruns, SystemTime::now());
            }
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
        Ok(status)
    }

    /// Records the `status` that was worked out from `task`, and closes the task if its pull
    /// request was merged. Returns `false` if the status has to be worked out anew.
    fn take_in(
        &mut self,
        task: &Task,
        pull_request: &PullRequest,
        status: PullRequestStatus,
        question: Question,
    ) -> Result<bool, Error> {
        let known = task.pull_request_status.as_ref();
        let is_known = known == Some(&status) && task.pull_request_unreachable.is_none();
        if status.state != PullRequestState::Merged {
            return self.record_status(task, status, is_known, question);
        }
        let recorded = {
            // A task that needs this one starts at the commit of the base branch that is
            // recorded last, so none starts before that.
            let _pause = QueuePause::new(self.scheduler, self.project);
            // Together, so that no client shows a merged task that is open, and so that the
            // status is not lost if Nook is killed. Only a task that stays open gets it alone.
            let new = (!is_known).then(|| status.clone());
            // If the merge could not be recorded either, every round hears of it anew.
            let is_due = self.scheduler.is_due_to_close(self.project, task);
            if is_due && self.close(task, pull_request, &status.commit, new) {
                Ok(true)
            } else {
                self.record_status(task, status, is_known, question)
            }
        };
        self.scheduler.start_queued_of_now(self.project);
        // The pull request of a task that started from this one may have waited for that.
        self.scheduler.0.to_push.notify_one();
        recorded
    }

    /// Records `status`, unless it `is_known` or GitHub has answered a later question. Returns
    /// `false` if it has to be worked out anew.
    fn record_status(
        &mut self,
        task: &Task,
        status: PullRequestStatus,
        is_known: bool,
        question: Question,
    ) -> Result<bool, Error> {
        let (scheduler, project) = (self.scheduler, self.project);
        // An answer that says nothing new keeps older ones out too.
        let is_wanted = || scheduler.takes_answer(project, task.id, question) && !is_known;
        self.store
            .record_pull_request_status(task, status, is_wanted)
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
        let base = &conflict.base_commit;
        let files = pull_request::fetch(self.repo, environment, base)
            .and_then(|()| merge(self.repo, base, &head, base));
        match files {
            // They can be of the base branch on GitHub, so of anyone who can write to it.
            Ok(merged) => {
                conflict.files = Some(merged.files.iter().map(|file| line(file)).collect());
            }
            Err(error) => tracing::warn!(
                project = self.project.as_str(),
                error = describe(&error),
                "could not find the files in conflict"
            ),
        }
    }

    /// Keeps the log of every job that did not succeed, next to the logs of the task, also of
    /// one that is listed as running again.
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
            let runs_again = check.runs_again();
            if !matches!(
                check.outcome,
                PullRequestCheckOutcome::Failed | PullRequestCheckOutcome::CutOff
            ) && !runs_again
            {
                continue;
            }
            let mut before = known.into_iter().flat_map(|known| &known.checks);
            check.log = before
                .find(|before| before.job == Some(job))
                .and_then(|before| before.log.clone());
            let tries = self
                .log_tries
                .entry((self.project.clone(), job, runs_again))
                .or_default();
            if let Some(log) = &check.log {
                // An older Nook kept what the job wrote.
                if *tries < LOG_TRIES {
                    *tries += 1;
                    match fs::read(log).and_then(|text| keep_log(log, &text)) {
                        Ok(()) => *tries = LOG_TRIES,
                        Err(error) => tracing::warn!(
                            task = %id,
                            job,
                            error = %error,
                            "could not make the log of a job plain text"
                        ),
                    }
                }
                continue;
            }
            if *tries >= LOG_TRIES {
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

    /// Closes a task whose pull request was merged with the commit `merged`, and records the new
    /// `status` with that. Returns whether it did. If that fails, a later round tries again, see
    /// [`not_closed`].
    fn close(
        &self,
        task: &Task,
        pull_request: &PullRequest,
        merged: &str,
        status: Option<PullRequestStatus>,
    ) -> bool {
        let (scheduler, project, id) = (self.scheduler, self.project, task.id);
        let is_new = status.is_some();
        let closed = match Pushing::new(scheduler, project, id) {
            // A person cleans or pushes it just now, which is nothing that they have to correct.
            Err(Error::PushInProgress { .. }) => {
                scheduler.note_not_tried(project, task, is_new);
                return false;
            }
            pushing => pushing.and_then(|pushing| {
                scheduler.close_merged(&pushing, project, id, pull_request, merged, status)
            }),
        };
        match closed {
            // The next round forgets the earlier tries. A client that did so before it hears that
            // the task is closed would show for a moment that it is merged and open.
            Ok(Some(closed)) => {
                tracing::info!(task = %id, reason = closed.task.reason, "closed the merged task");
                return true;
            }
            // Nook leaves it to a person to close it.
            Ok(None) => scheduler.forget_unclosed(project, &[id]),
            Err(error) => scheduler.note_not_closed(project, task, is_new, &error),
        }
        false
    }
}

/// Whether both are the same `owner/name` to GitHub.
fn is_same(repository: &str, other: &str) -> bool {
    repository.eq_ignore_ascii_case(other)
}

/// What the user is told about `error`.
pub(super) fn detail_of(error: Error) -> String {
    match error {
        Error::GitHub { detail } => detail,
        error => describe(&error),
    }
}

/// Writes the end of `log` to `path`, as plain text: people and agents are told the path and
/// print the file, and anyone whose code the job ran can write to its log.
fn keep_log(path: &Path, log: &[u8]) -> io::Result<()> {
    let text = plain(&String::from_utf8_lossy(log));
    let from = text.ceil_char_boundary(text.len().saturating_sub(LOG_LIMIT));
    private::create_parent(path)?;
    private::replace(path, &text.as_bytes()[from..])
}

#[cfg(test)]
mod tests;
