//! Following the pull requests of the tasks on GitHub until they are merged.
//!
//! GitHub is asked for every open pull request of a project, and for every closed one that
//! nobody has decided about, because it can be opened again, in one request, once per
//! [`INTERVAL`] and after each push. Its request limit is therefore far away, however many
//! tasks there are. While GitHub refuses to answer, it is asked less and less often. Without a
//! connection it is asked as often as ever, which costs GitHub nothing and finds out soon that
//! it is back. Either way the last answer stays. The same request asks for the [`issues`] of a
//! project that wants them, which become tasks by their [`label`], and whose labels also give
//! the tasks their [`priority`]. A project without them and without such a pull request asks
//! for nothing.
//!
//! Only what changed is recorded. What GitHub says changes no verdict: what of it needs
//! the user is derived from the last answer, see
//! [`problems`](crate::records::pull_request::problems). Only a merge changes the state of
//! a task, which is then closed.
//!
//! Each project is followed on its own, so that one whose GitHub or remote does not answer holds
//! up no other one. In a project, everything that GitHub said is recorded before Nook gets what
//! takes longer: the logs of failed jobs and the files in conflict.
//!
//! Nothing here is remembered over a restart but what is in the event store, and every
//! step can be done again.

mod answers;
mod blockers;
mod issues;
mod label;
mod not_closed;
mod priority;

use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, SystemTime};
use std::{fs, io};

use tokio::sync::{Semaphore, watch};
use tokio::task::{AbortHandle, JoinSet, spawn_blocking};
use tokio::time::sleep;

pub(super) use self::answers::Questions;
use self::answers::{Answer, Question};
use self::issues::Reading;
pub(crate) use self::not_closed::Unclosed;
use super::{Pushing, QueuePause, Scheduler};
use crate::Error;
use crate::records::config::{IssueLabels, load_project};
use crate::records::pull_request::merged::unknown;
use crate::records::pull_request::{
    self, BATCH, Mergeability, PullRequestCheckOutcome, PullRequestState, PullRequestStatus,
    PullRequestUnreachable,
};
use crate::records::store::EventStore;
use crate::records::task::{Task, TaskId};
use crate::repository::bases::{has_commit, is_ancestor};
use crate::repository::git::merge;
use crate::repository::github::{GitHub, Part, line, repository_of};
use crate::repository::project::{ProjectName, Registry};
use crate::run::worktree::{self, Ended, Outcome};
use crate::system::error::describe;
use crate::system::private;
use nook_protocol::event::{Event, PullRequest};
use nook_protocol::text::plain;

/// How often GitHub is asked about the pull requests and the issues of a project.
pub(crate) const INTERVAL: Duration = Duration::from_secs(60);

/// The most intervals from one try to the next while GitHub refuses to answer.
pub(super) const LONGEST_PAUSE: u32 = 10;

/// How many projects are asked about at the same time.
const AT_ONCE: usize = 8;

/// How often the log of a failed job is asked for. GitHub may have it a little later than
/// the result, or never.
const LOG_TRIES: u32 = 3;

/// The most bytes that are kept of the log of a job. The end says why it failed.
const LOG_LIMIT: usize = 4 * 1024 * 1024;

/// What is known of a project from one round to the next.
#[derive(Debug, Default)]
struct Memory {
    pace: Pace,
    /// How often the log of each job was asked for.
    log_tries: HashMap<u64, u32>,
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
    log_tries: &'a mut HashMap<u64, u32>,
}

/// Tasks with their pull requests, by the repository of these.
type Followed = BTreeMap<String, Pulls>;

/// Those that are open or that GitHub was not asked about yet, and those that were closed.
#[derive(Default)]
struct Pulls {
    open: Vec<(Task, PullRequest)>,
    closed: Vec<(Task, PullRequest)>,
}

/// A pull request of a task of which GitHub has said something that is not complete yet.
type Unfinished<'a> = (GitHub<'a>, TaskId, &'a PullRequest);

/// How a round went.
#[derive(Default)]
struct Asked<'a> {
    has_answer: bool,
    has_failed: bool,
    /// Why GitHub did not answer, if there was no connection.
    no_answer: Option<String>,
    unfinished: Vec<Unfinished<'a>>,
}

impl Scheduler {
    /// Follows the pull requests of every project, with `interval` between two rounds of each.
    /// Never returns.
    pub(crate) async fn follow_pull_requests(self, interval: Duration) {
        let mut followed = HashMap::<ProjectName, AbortHandle>::new();
        let mut loops = JoinSet::new();
        let pushed = watch::Sender::new(());
        let turns = Arc::new(Semaphore::new(AT_ONCE));
        loop {
            let this = self.clone();
            // A panic is already reported by the panic hook.
            let projects = spawn_blocking(move || this.projects_to_follow()).await;
            while loops.try_join_next().is_some() {}
            for project in projects.unwrap_or_default() {
                if { followed.get(&project) }.is_some_and(|it| !it.is_finished()) {
                    continue;
                }
                let (this, name, turns) = (self.clone(), project.clone(), Arc::clone(&turns));
                let follow = this.follow_project(name, interval, pushed.subscribe(), turns);
                followed.insert(project, loops.spawn(follow));
            }
            tokio::select! {
                () = sleep(interval) => {}
                () = self.0.pushed.notified() => {
                    pushed.send_replace(());
                }
            }
        }
    }

    fn projects_to_follow(&self) -> Vec<ProjectName> {
        match Registry::load(&self.0.nook) {
            Ok(registry) => registry.projects().map(|project| project.name).collect(),
            Err(error) => {
                tracing::error!(error = describe(&error), "could not read the projects");
                Vec::new()
            }
        }
    }

    /// Follows `project` until it is removed. What is `pushed` during a round leads to another
    /// one right after it.
    async fn follow_project(
        self,
        project: ProjectName,
        interval: Duration,
        mut pushed: watch::Receiver<()>,
        turns: Arc<Semaphore>,
    ) {
        let mut memory = Memory::default();
        loop {
            let turn = turns.acquire().await;
            let (this, name) = (self.clone(), project.clone());
            let round = spawn_blocking(move || {
                let is_there = this.ask_about_project(&name, &mut memory);
                (is_there, memory)
            });
            let is_there;
            // A panic is already reported by the panic hook.
            (is_there, memory) = round.await.unwrap_or((true, Memory::default()));
            drop(turn);
            if !is_there {
                return;
            }
            tokio::select! {
                () = sleep(interval) => {}
                Ok(()) = pushed.changed() => memory.pace.pause = 0,
            }
        }
    }

    /// Returns whether there is still such a project.
    fn ask_about_project(&self, name: &ProjectName, memory: &mut Memory) -> bool {
        // Whoever looks for new projects says why it cannot be read.
        let Ok(registry) = Registry::load(&self.0.nook) else {
            return true;
        };
        let Ok(project) = registry.find_by_name(name) else {
            return false;
        };
        // Reading the settings takes a while, and a first task that comes meanwhile is
        // for the next round.
        let Some(has_database) = self.look_for_database(name) else {
            return true;
        };
        let loaded = load_project(&self.0.nook, name);
        let labels = loaded.map(|(_, loaded)| {
            let config = loaded.config;
            config.reads_issues.then_some(config.issue_labels)
        });
        // Without a task, only the issues are a reason to have a database.
        if !has_database && !matches!(labels, Ok(Some(_))) {
            return true;
        }
        // One that was there and is not anymore went with its project, which gets no other one.
        let store = if has_database {
            self.open_store(name)
        } else {
            self.0.stores.create(name)
        };
        let asked = store.and_then(|store| {
            let mut round = Round {
                scheduler: self,
                project: name,
                repo: &project.git_dir,
                store,
                log_tries: &mut memory.log_tries,
            };
            round.ask(&mut memory.pace, labels)
        });
        if let Err(error) = asked {
            tracing::error!(
                project = name.as_str(),
                error = describe(&error),
                "could not follow the pull requests and the issues of the project"
            );
        }
        true
    }

    /// Asks GitHub about the pull request of the task `id` now, if it has one that was not
    /// merged. One that was closed can be open again.
    ///
    /// What is recorded then is this answer, or one that was asked for later. So the caller
    /// can decide by it.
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
        };
        if round.observe(id, &pull_request, &Answer { to, status })? {
            round.complete(&[(github, id, &pull_request)])?;
        }
        Ok(())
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
        let is_known = task.commit.as_ref() == Some(&pull_request.commit);
        if !is_known && worktree::may_close_merged(&task, pull_request) {
            // Somebody can have pushed after the commit of the task, from another clone. Only what was
            // merged says then whether it has that commit too. GitHub can take a while, so this
            // comes before `closing`, which keeps the queue from going on. If the task gets another
            // commit meanwhile, what is missing is an error, and a later try gets it.
            pull_request::fetch(&registered.git_dir, &self.0.environment, merged)
                .map_err(|error| unknown(pull_request, error))?;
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

impl<'r> Round<'r> {
    /// The tasks to ask about, and whether one waits for a connection to be pushed. Closes the
    /// merged ones.
    fn followed(&self) -> Result<(Followed, bool), Error> {
        let mut followed = Followed::new();
        let mut waits_to_push = false;
        // Before the tasks are read, because a task can become known as merged at any moment.
        let mut closed = self.scheduler.tried_to_close(self.project);
        for task in self.store.tasks()? {
            waits_to_push |= { task.push_failed.as_ref() }.is_some_and(|it| it.tries_again);
            let Some(pull_request) = task.pull_request.clone() else {
                continue;
            };
            if task.state.is_closed() {
                continue;
            }
            closed.retain(|id| *id != task.id);
            let known = task.pull_request_status.as_ref();
            match known.map(|known| (known.state, &known.commit)) {
                Some((PullRequestState::Closed, _)) if !task.closed_undecided => {}
                None | Some((PullRequestState::Open | PullRequestState::Closed, _)) => {
                    if let Some(repository) = pull_request::repository_with(&pull_request) {
                        let pulls = followed.entry(repository).or_default();
                        let was_closed =
                            known.is_some_and(|known| known.state == PullRequestState::Closed);
                        let tasks = if was_closed {
                            &mut pulls.closed
                        } else {
                            &mut pulls.open
                        };
                        tasks.push((task, pull_request));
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
        Ok((followed, waits_to_push))
    }

    /// Asks about the open pull requests, the closed ones that nobody has decided about, and the
    /// issues with the `labels`, the setting of the project.
    fn ask(
        &mut self,
        pace: &mut Pace,
        labels: Result<Option<IssueLabels>, Error>,
    ) -> Result<(), Error> {
        let (mut followed, waits_to_push) = self.followed()?;
        let alone = self.scheduler.follow_issues_alone(self.project);
        let mut reading = self.start_reading(labels)?;
        if followed.is_empty() && reading.is_none() {
            if !waits_to_push {
                return Ok(());
            }
            followed.insert(repository_of(self.repo)?, Pulls::default());
        }
        if pace.pause > 0 {
            pace.pause -= 1;
            return Ok(());
        }

        if let Some(Reading { repository, .. }) = &reading
            && !followed.keys().any(|known| is_same(known, repository))
        {
            followed.insert(repository.clone(), Pulls::default());
        }
        let mut asked = self.ask_all(&followed, reading.as_mut(), pace, waits_to_push)?;
        if let Some(reading) = &mut reading {
            asked.has_failed |= reading.has_failed();
            self.finish(reading)?;
        }
        drop(alone);
        if asked.no_answer.is_some() {
            return Ok(());
        }
        pace.failures = if asked.has_failed {
            pace.failures + 1
        } else {
            0
        };
        pace.pause = 2_u32.saturating_pow(pace.failures).min(LONGEST_PAUSE) - 1;
        if waits_to_push && asked.has_answer {
            self.scheduler.repeat_pushes(self.project)?;
        }
        self.complete(&asked.unfinished)
    }

    /// Asks GitHub about all of `followed`, and for the issues of `reading`. If there is nothing to
    /// ask for, a push that `waits_to_push` is a reason to find out whether GitHub answers.
    fn ask_all<'a>(
        &mut self,
        followed: &'a Followed,
        mut reading: Option<&mut Reading>,
        pace: &mut Pace,
        waits_to_push: bool,
    ) -> Result<Asked<'a>, Error>
    where
        'r: 'a,
    {
        let last_answer = pace.last_answer;
        let mut round = Asked::default();
        for (repository, pulls) in followed {
            let github = GitHub {
                environment: &self.scheduler.0.environment,
                repository,
            };
            let mut reading =
                { reading.as_mut() }.filter(|reading| is_same(&reading.repository, repository));
            let mut open_chunks = pulls.open.chunks(BATCH);
            let mut closed_chunks = pulls.closed.chunks(BATCH);
            loop {
                let asked = [
                    (pull_request::PULLS, &mut open_chunks),
                    (pull_request::CLOSED_PULLS, &mut closed_chunks),
                ];
                let asked = asked.map(|(name, chunks)| {
                    let tasks = chunks.next().unwrap_or_default();
                    let numbers = tasks.iter().map(|(_, it)| it.number);
                    (name, tasks, numbers.collect::<Vec<u64>>())
                });
                let mut parts = reading.as_ref().map_or_default(|reading| reading.parts());
                let asks_for_issues = !parts.is_empty();
                for (name, _, numbers) in asked.iter().filter(|(.., numbers)| !numbers.is_empty()) {
                    parts.push(pull_request::statuses(name, numbers));
                }
                if parts.is_empty() {
                    // Whether GitHub answers is all that a push waits for.
                    if !waits_to_push || round.has_answer || round.has_failed {
                        break;
                    }
                    parts.push(Part {
                        name: "repository",
                        fields: "id".to_owned(),
                        fragments: "",
                        may_lack: |_| false,
                    });
                }
                let question = self.scheduler.new_question();
                // Each try can take a minute, so the rest waits for the next round.
                let mut answers = match round.no_answer.clone() {
                    Some(detail) => Err(detail),
                    None => github.ask(&parts).map_err(|error| {
                        let is_away = error.is_no_answer();
                        let detail = detail_of(error);
                        round.no_answer = is_away.then(|| detail.clone());
                        detail
                    }),
                };
                round.has_failed |= answers.is_err();
                round.has_answer |= answers.is_ok();
                if asks_for_issues && let Some(reading) = &mut reading {
                    match &mut answers {
                        Ok(answers) => reading.take(answers),
                        Err(detail) => reading.fail(detail.clone()),
                    }
                }
                for (name, tasks, numbers) in asked {
                    if numbers.is_empty() {
                        continue;
                    }
                    let statuses = answers.as_mut().map_err(|detail| detail.clone());
                    let statuses = statuses.and_then(|answers| {
                        pull_request::read_statuses(answers, name, &numbers).map_err(detail_of)
                    });
                    match &statuses {
                        Ok(_) => pace.last_answer = Some(SystemTime::now()),
                        Err(_) => round.has_failed |= name == pull_request::PULLS,
                    }
                    let left = self.take_statuses(tasks, question, statuses, last_answer)?;
                    round
                        .unfinished
                        .extend(left.into_iter().map(|(id, it)| (github, id, it)));
                }
            }
        }
        Ok(round)
    }

    /// Takes in what GitHub said to `question` about the pull requests of `tasks`, or why it
    /// said nothing. Returns those that are to be [completed](Self::complete).
    fn take_statuses<'a>(
        &mut self,
        tasks: &'a [(Task, PullRequest)],
        question: Question,
        statuses: Result<HashMap<u64, PullRequestStatus>, String>,
        last_answer: Option<SystemTime>,
    ) -> Result<Vec<(TaskId, &'a PullRequest)>, Error> {
        let mut unfinished = Vec::new();
        let mut statuses = match statuses {
            Ok(statuses) => statuses,
            Err(detail) => {
                for (task, pull_request) in tasks {
                    self.lost(task, pull_request, last_answer, &detail)?;
                }
                return Ok(unfinished);
            }
        };
        for (task, pull_request) in tasks {
            if let Some(status) = statuses.remove(&pull_request.number) {
                let to = question;
                if self.observe(task.id, pull_request, &Answer { to, status })? {
                    unfinished.push((task.id, pull_request));
                }
            } else {
                let detail = "GitHub does not show this pull request";
                self.lost(task, pull_request, last_answer, detail)?;
            }
        }
        Ok(unfinished)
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
    /// Returns whether it is to be [completed](Self::complete).
    fn observe(
        &mut self,
        id: TaskId,
        pull_request: &PullRequest,
        answer: &Answer,
    ) -> Result<bool, Error> {
        loop {
            let task = self.store.task(id)?;
            // It was asked before a push, or before the task was closed.
            if task.pull_request.as_ref() != Some(pull_request) || task.state.is_closed() {
                return Ok(false);
            }
            let status = self.work_out(&task, pull_request, answer.status.clone())?;
            let is_unfinished = self.lacks_details(&status);
            if self.take_in(&task, pull_request, status, answer.to)? {
                return Ok(is_unfinished);
            }
        }
    }

    /// Adds to `status`, which GitHub said, what is known about the pull request of `task`.
    fn work_out(
        &self,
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
        if let Some(known) = known {
            take_over_details(&mut status, known);
        }
        Ok(status)
    }

    /// Whether there is something in `status` that [`complete`](Self::complete) still gets.
    fn lacks_details(&self, status: &PullRequestStatus) -> bool {
        let lacks_files = matches!(&status.mergeability,
            Mergeability::Conflict(conflict) if conflict.files.is_none());
        let failed = { status.checks.iter() }
            .filter(|check| check.outcome == PullRequestCheckOutcome::Failed);
        let is_due = |job| {
            self.log_tries
                .get(job)
                .is_none_or(|tries| *tries < LOG_TRIES)
        };
        lacks_files || failed.filter_map(|check| check.job.as_ref()).any(is_due)
    }

    /// Gets what is missing in the recorded statuses of `unfinished`: the logs of the failed jobs,
    /// and then the files in conflict, which can need another connection. Each ends for this
    /// round at the first one without an answer, because each try can take minutes.
    fn complete(&mut self, unfinished: &[Unfinished<'_>]) -> Result<(), Error> {
        let details: [fn(&mut Self, &Unfinished<'_>, &mut PullRequestStatus) -> _; 2] =
            [Self::keep_logs, Self::find_conflict];
        for get in details {
            for of @ (_, id, pull_request) in unfinished {
                let Some((_, mut found)) = self.followed_status(*id, pull_request)? else {
                    continue;
                };
                let has_answer = get(self, of, &mut found);
                // Something newer can be recorded by now, which stays.
                while let Some((task, known)) = self.followed_status(*id, pull_request)? {
                    let mut status = known.clone();
                    take_over_details(&mut status, &found);
                    let is_known = status == known;
                    if is_known
                        || self
                            .store
                            .record_pull_request_status(&task, status, || true)?
                    {
                        break;
                    }
                }
                if !has_answer {
                    break;
                }
            }
        }
        Ok(())
    }

    /// The task `id` and what is recorded of its `pull_request`, while that is followed.
    fn followed_status(
        &self,
        id: TaskId,
        pull_request: &PullRequest,
    ) -> Result<Option<(Task, PullRequestStatus)>, Error> {
        let task = self.store.task(id)?;
        let is_followed =
            task.pull_request.as_ref() == Some(pull_request) && !task.state.is_closed();
        let status = task.pull_request_status.clone().filter(|_| is_followed);
        Ok(status.map(|status| (task, status)))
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
            let is_open_again =
                status.state == PullRequestState::Open && task.is_left_in_the_queue();
            let is_up_to_date = self.record_status(task, status, is_known, question)?;
            if is_open_again {
                self.scheduler.start_queued_of_now(self.project);
            }
            return Ok(is_up_to_date);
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
    /// agent can merge it without asking GitHub. Returns `false` if the remote does not answer.
    fn find_conflict(&mut self, _: &Unfinished<'_>, status: &mut PullRequestStatus) -> bool {
        let head = &status.commit;
        let Mergeability::Conflict(conflict) = &mut status.mergeability else {
            return true;
        };
        if conflict.files.is_some() {
            return true;
        }
        let environment = &self.scheduler.0.environment;
        let base = &conflict.base_commit;
        let files = pull_request::fetch(self.repo, environment, base)
            .and_then(|()| merge(self.repo, base, head, base));
        match files {
            // They can be of the base branch on GitHub, so of anyone who can write to it.
            Ok(merged) => {
                conflict.files = Some(merged.files.iter().map(|file| line(file)).collect());
                true
            }
            Err(error) => {
                tracing::warn!(
                    project = self.project.as_str(),
                    error = describe(&error),
                    "could not find the files in conflict"
                );
                !error.is_no_answer()
            }
        }
    }

    /// Keeps the log of every job that did not succeed, next to the logs of the task. Returns
    /// `false` if GitHub does not answer.
    fn keep_logs(
        &mut self,
        (github, id, _): &Unfinished<'_>,
        status: &mut PullRequestStatus,
    ) -> bool {
        let dir = self.scheduler.0.nook.task_logs(self.project, *id);
        let dir = dir.join("pull-request");
        for check in &mut status.checks {
            let Some(job) = check.job else { continue };
            if check.outcome != PullRequestCheckOutcome::Failed {
                continue;
            }
            let tries = self.log_tries.entry(job).or_default();
            if *tries >= LOG_TRIES {
                continue;
            }
            *tries += 1;
            if let Some(log) = &check.log {
                // An older Nook kept what the job wrote.
                match fs::read(log).and_then(|text| keep_log(log, &text)) {
                    Ok(()) => *tries = LOG_TRIES,
                    Err(error) => tracing::warn!(
                        task = %id,
                        job,
                        error = %error,
                        "could not make the log of a job plain text"
                    ),
                }
                continue;
            }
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
                Err(error) => {
                    tracing::warn!(
                        task = %id,
                        job,
                        error = describe(&error),
                        "could not get the log of a job"
                    );
                    if error.is_no_answer() {
                        return false;
                    }
                }
            }
        }
        true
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

/// Fills in what `status` lacks and `known` has: the logs of the same jobs, and the files of the
/// same conflict.
fn take_over_details(status: &mut PullRequestStatus, known: &PullRequestStatus) {
    for check in &mut status.checks {
        if check.outcome == PullRequestCheckOutcome::Failed && check.log.is_none() {
            let mut same = known.checks.iter().filter(|it| it.job == check.job);
            check.log = same.find_map(|it| it.log.clone().filter(|_| check.job.is_some()));
        }
    }
    if let (Mergeability::Conflict(conflict), Mergeability::Conflict(before)) =
        (&mut status.mergeability, &known.mergeability)
        && conflict.files.is_none()
        && status.commit == known.commit
        && conflict.base_commit == before.base_commit
    {
        conflict.files.clone_from(&before.files);
    }
}

/// Whether both are the same `owner/name` to GitHub.
fn is_same(repository: &str, other: &str) -> bool {
    repository.eq_ignore_ascii_case(other)
}

/// What the user is told about `error`.
pub(super) fn detail_of(error: Error) -> String {
    match error {
        Error::GitHub { detail } | Error::NoAnswer { detail, .. } => detail,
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
