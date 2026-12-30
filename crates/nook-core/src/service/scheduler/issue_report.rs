//! Writing the state of each task to the issue that it was made from, if `[github.issues]`
//! says so. [`crate::records::issue::report`] has what is written.
//!
//! Every round compares what the issue of each task is to say with what was written there last.
//! So a state that lasts shorter than a round is left out, and nothing is remembered over a
//! restart but [that text](crate::records::store). Nothing here changes a task. If GitHub does not
//! take something, the details of the task say why, and it is tried again after longer and longer
//! pauses, for each task on its own.
//!
//! The file that a task is from can give it another issue, or none. That says nothing here: a
//! round finds out that something was written to an issue that the task does not have, and says
//! there that the task has left it. So it is also done after a daemon was killed, and an issue
//! that takes nothing does not hold up the new one.
//!
//! This has a loop of its own, so that a slow answer holds up neither a merge nor a push.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::time::{Duration, SystemTime};

use nook_protocol::event::SignalKind;
use tokio::task::spawn_blocking;
use tokio::time::sleep;

use super::Scheduler;
use super::follow::{LONGEST_PAUSE, detail_of};
use crate::Error;
use crate::records::config::{IssueWriting, load_project};
use crate::records::issue::report::{Change, IssuePlace, IssueReport, Label, repository_of_issue};
use crate::records::store::EventStore;
use crate::records::task::{Task, TaskId, TaskState};
use crate::repository::github::GitHub;
use crate::repository::project::{ProjectName, Registry};
use crate::system::error::describe;

/// A task and the number of its issue, or of one that it had before.
type Key = (ProjectName, TaskId, u64);

/// An issue: its repository in small letters, and its number.
type IssueKey = (String, u64);

/// The tasks that were made from issues, of every project.
#[derive(Debug, Default)]
struct Sharers {
    /// Each task with its issue, by the repository in the address of that. One that was written
    /// to and that the task has left counts too.
    tasks: Vec<(IssueKey, Key)>,
    names: Names,
}

impl Sharers {
    /// Adds what the task of `key` has to do with the issue at `place`.
    fn add(&mut self, key: Key, place: &IssuePlace, report: Option<&IssueReport>) {
        if let Some(report) = report {
            let now = report.repository(&place.repository);
            self.names.join(&place.repository, now);
        }
        self.tasks.push((key_of(place), key));
    }
}

fn key_of(place: &IssuePlace) -> IssueKey {
    (place.repository.to_ascii_lowercase(), place.number)
}

/// Which names in small letters mean the same repository, because GitHub said so to a task.
/// Another task may know the repository only by its older name, or only by its newer one.
#[derive(Debug, Default)]
struct Names(HashMap<String, String>);

impl Names {
    fn join(&mut self, one: &str, other: &str) {
        let (one, other) = (self.of(one), self.of(other));
        // One that led to itself would have no end.
        if one != other {
            self.0.insert(one, other);
        }
    }

    /// The one name that stands for all that mean the same as `name`.
    fn of(&self, name: &str) -> String {
        let mut name = name.to_ascii_lowercase();
        while let Some(next) = self.0.get(&name) {
            name.clone_from(next);
        }
        name
    }
}

/// What is known from one round to the next.
#[derive(Debug, Default)]
struct Memory {
    /// The tasks whose issue could not be written to.
    paces: HashMap<Key, Pace>,
    /// The signals of the tasks in Needs review, so that their events are not read each time.
    signals: HashMap<Key, Signals>,
}

impl Memory {
    /// Takes over what was known `before` about the tasks of `project`, which could not be read
    /// in this round. So the pauses do not begin again.
    fn keep(&mut self, before: &Self, project: &ProjectName) {
        let is_of_project = |key: &Key| key.0 == *project;
        let paces = before.paces.iter().filter(|(key, _)| is_of_project(key));
        self.paces
            .extend(paces.map(|(key, pace)| (key.clone(), *pace)));
        let signals = before.signals.iter().filter(|(key, _)| is_of_project(key));
        self.signals
            .extend(signals.map(|(key, signals)| (key.clone(), signals.clone())));
    }
}

/// How often the issue of a task could not be written to.
#[derive(Debug, Clone, Copy, Default)]
struct Pace {
    /// How many tries in a row failed.
    failures: u32,
    /// How many rounds to leave out.
    pause: u32,
}

/// The signals with which a task came to Needs review.
#[derive(Debug, Clone)]
struct Signals {
    /// The event that brought it there, and when. A project that was removed and added again
    /// can have another task with the same number and the same event.
    since: (u64, SystemTime),
    kinds: Vec<SignalKind>,
}

/// An issue that a task has, or that something was written to before the task left it.
struct Told {
    id: TaskId,
    place: IssuePlace,
    /// `None` if the task has left the issue.
    task: Option<Task>,
    /// What was written there, if anything was.
    report: Option<IssueReport>,
}

/// An issue that does not say yet what it should.
#[derive(Debug)]
struct Job {
    key: Key,
    issue: IssueKey,
    /// The address of the issue, whose repository may be called something else now.
    place: IssuePlace,
    change: Change,
    report: IssueReport,
    /// Every task of the issue, also those of which nothing is written now.
    sharers: Vec<Key>,
}

impl Scheduler {
    /// Writes the states of the tasks of every project to their issues, with `interval` between
    /// two rounds. Never returns.
    pub(crate) async fn report_to_issues(self, interval: Duration) {
        let mut memory = Memory::default();
        loop {
            memory = self.report_once(memory).await;
            sleep(interval).await;
        }
    }

    async fn report_once(&self, mut memory: Memory) -> Memory {
        let this = self.clone();
        let look = spawn_blocking(move || {
            let jobs = this.issues_to_write(&mut memory);
            (memory, jobs)
        });
        // A panic is already reported by the panic hook.
        let (mut memory, jobs) = look.await.unwrap_or_default();
        // One after the other, so that a daemon that ends waits for no more than one.
        for job in jobs {
            let (this, key) = (self.clone(), job.key.clone());
            let is_written = spawn_blocking(move || this.write_issue(job)).await;
            if is_written.unwrap_or(false) {
                memory.paces.remove(&key);
            } else {
                let pace = memory.paces.entry(key).or_default();
                pace.failures += 1;
                pace.pause = 2_u32.saturating_pow(pace.failures).min(LONGEST_PAUSE) - 1;
            }
        }
        memory
    }

    /// The issues that are to be written to in this round. `memory` keeps only what is about
    /// tasks that still need it.
    fn issues_to_write(&self, memory: &mut Memory) -> Vec<Job> {
        let registry = match Registry::load(&self.0.nook) {
            Ok(registry) => registry,
            Err(error) => {
                tracing::error!(error = describe(&error), "could not read the projects");
                return Vec::new();
            }
        };
        let before = std::mem::take(memory);
        let mut found = Vec::new();
        let mut all = Sharers::default();
        let mut knows_all = true;
        // The numbers of the issues that have a task of which it is not known whether it needs a
        // label. The repository can have been renamed since such a task heard of it, so it is
        // not compared.
        let mut unsure = HashSet::new();
        for project in registry.projects() {
            if self.look_for_database(&project.name).is_none() {
                // One of its tasks can need a label.
                knows_all = false;
                memory.keep(&before, &project.name);
                continue;
            }
            let earlier = all.tasks.len();
            let jobs = { self.tasks_with_issue(&project.name, &mut all) }
                .inspect_err(|_| knows_all = false)
                .and_then(|with_issue| match with_issue {
                    Some((store, told)) => {
                        self.issues_of_project(&project.name, &store, told, &before, memory)
                    }
                    None => Ok(Vec::new()),
                });
            match jobs {
                Ok(of_project) => found.extend(of_project),
                Err(error) => {
                    unsure.extend(all.tasks[earlier..].iter().map(|((_, number), _)| *number));
                    memory.keep(&before, &project.name);
                    tracing::error!(
                        project = project.name.as_str(),
                        error = describe(&error),
                        "could not find out what to write to the issues of the project"
                    );
                }
            }
        }
        // Two projects can be clones of one repository, so an issue can have tasks of both.
        let Sharers { tasks, names } = all;
        let mut sharers: HashMap<IssueKey, Vec<Key>> = HashMap::new();
        for ((repository, number), key) in tasks {
            let issue = (names.of(&repository), number);
            sharers.entry(issue).or_default().push(key);
        }
        let mut labels: HashMap<IssueKey, BTreeSet<Label>> = HashMap::new();
        for job in &mut found {
            job.issue.0 = names.of(&job.issue.0);
            let labels = labels.entry(job.issue.clone()).or_default();
            labels.extend(job.change.label);
        }
        found.retain_mut(|job| {
            job.sharers.clone_from(&sharers[&job.issue]);
            job.change.labels_of_issue.clone_from(&labels[&job.issue]);
            if job.report.has(&job.change) {
                self.forget_problem(&job.key, &mut job.report);
                return false;
            }
            let pace = before.paces.get(&job.key).copied();
            if !knows_all || unsure.contains(&job.place.number) {
                job.change.keep_labels();
                if job.report.has(&job.change) {
                    // Only a label is left to remove, which has to wait for the next round.
                    memory
                        .paces
                        .extend(pace.map(|pace| (job.key.clone(), pace)));
                    return false;
                }
            }
            let Some(pace) = pace else {
                return true;
            };
            let pause = pace.pause.saturating_sub(1);
            memory.paces.insert(job.key.clone(), Pace { pause, ..pace });
            pace.pause == 0
        });
        found
    }

    /// The issues that the tasks of `project` were made from, if there are some, and those that a
    /// task has left. Adds each of the tasks to those that share its issue. This reads only the
    /// database, so that they are known also if the settings of the project cannot be read.
    fn tasks_with_issue(
        &self,
        project: &ProjectName,
        sharers: &mut Sharers,
    ) -> Result<Option<(EventStore, Vec<Told>)>, Error> {
        let store = self.open_store(project)?;
        let mut reports = store.issue_reports()?;
        let mut all = Vec::new();
        for task in store.tasks()? {
            let (id, number) = (task.id, task.issue_number());
            let reports = reports.remove(&id).unwrap_or_default().into_iter();
            let (mut now, left): (Vec<_>, Vec<_>) = reports.partition(|it| it.is_about(number));
            all.extend(left.into_iter().filter_map(|report| {
                Some(Told {
                    id,
                    place: report.issue.clone()?,
                    task: None,
                    report: Some(report),
                })
            }));
            let place = task.issue.as_ref().and_then(|issue| {
                Some(IssuePlace {
                    repository: repository_of_issue(issue)?,
                    number: issue.number,
                })
            });
            all.extend(place.map(|place| Told {
                id,
                place,
                task: Some(task),
                report: now.pop(),
            }));
        }
        for told in &all {
            let key = (project.clone(), told.id, told.place.number);
            sharers.add(key, &told.place, told.report.as_ref());
        }
        Ok((!all.is_empty()).then_some((store, all)))
    }

    /// What these issues of the tasks of `project` are to say, also if they say it already.
    /// `labels_of_issue` and `sharers` of the jobs are still empty.
    fn issues_of_project(
        &self,
        project: &ProjectName,
        store: &EventStore,
        told: Vec<Told>,
        before: &Memory,
        memory: &mut Memory,
    ) -> Result<Vec<Job>, Error> {
        let writing = load_project(&self.0.nook, project)?.1.config.issue_writing;
        let key_of_task = |told: &Told| (project.clone(), told.id, told.place.number);
        if writing == IssueWriting::Off {
            for mut told in told {
                let key = key_of_task(&told);
                if let Some(report) = &mut told.report {
                    self.forget_problem(&key, report);
                }
            }
            return Ok(Vec::new());
        }

        let activities = self.read_activities(project);
        let mut found = Vec::new();
        for told in told {
            let key = key_of_task(&told);
            let Told {
                id,
                place,
                task,
                report,
            } = told;
            let change = if let Some(mut task) = task {
                // Turning this on says nothing on the issues of tasks that are long over.
                if report.is_none() && task.state.is_closed() {
                    continue;
                }
                task.tell(activities.get(&id).copied());
                let signals = signals_of(store, &task, &key, before, memory);
                let signals = signals.or_else(|error| without_reasons(id, error))?;
                let mut change = Change::of(&task, &signals);
                if writing != IssueWriting::CommentAndLabels {
                    change.label = None;
                }
                change
            } else {
                Change::left(id)
            };
            let report = report.unwrap_or_else(|| IssueReport::new(id, place.clone()));
            found.push(Job {
                key,
                issue: key_of(&place),
                place,
                change,
                report,
                sharers: Vec::new(),
            });
        }
        Ok(found)
    }

    /// Takes the problem of an earlier try out of `report`, because nothing is to be written.
    fn forget_problem(&self, (project, id, _): &Key, report: &mut IssueReport) {
        if report.problem.take().is_none() || self.look_for_database(project) != Some(true) {
            return;
        }
        let store = self.open_store(project);
        if let Err(error) = store.and_then(|mut store| store.save_issue_report(*id, report)) {
            tracing::error!(
                task = %id,
                error = describe(&error),
                "could not take back why an issue could not be written to"
            );
        }
    }

    /// Writes to one issue. Returns whether it says now what it should. If not, the details of
    /// the task say why.
    fn write_issue(&self, job: Job) -> bool {
        let Job {
            key: (project, id, number),
            place,
            change,
            mut report,
            sharers,
            ..
        } = job;
        match self.look_for_database(&project) {
            Some(true) => {}
            // The project may have been removed since the round began.
            Some(false) => return true,
            // What was written could not be recorded.
            None => return false,
        }
        // Until this try has ended, the report keeps the problem of the one before.
        let written = self.open_store(&project).and_then(|mut store| {
            // Another task of the issue may have removed a label since the round began.
            if let Some(now) = store.issue_report(id, number)? {
                report = now;
            }
            let github = GitHub {
                environment: &self.0.environment,
                repository: &place.repository,
            };
            let save = |report: &IssueReport| store.save_issue_report(id, report);
            let doubt = |label| self.doubt_label(&sharers, label);
            let written = report.write(&github, number, &change, save, doubt);
            report.problem = written.err().map(detail_of);
            store.save_issue_report(id, &report)
        });
        if let Err(error) = &written {
            tracing::error!(
                task = %id,
                error = describe(error),
                "could not keep what was written to the issue of a task"
            );
        }
        if let Some(problem) = &report.problem {
            tracing::warn!(task = %id, error = problem, "could not write to the issue of a task");
        }
        written.is_ok() && report.problem.is_none()
    }

    /// Lets the reports of `tasks` count `label` as not set, because it is about to be removed
    /// from their issue. So one that needs it later sets it again.
    fn doubt_label(&self, tasks: &[Key], label: Label) -> Result<(), Error> {
        for (project, id, number) in tasks {
            // That of a project that was removed is empty. If nobody can tell, the label stays.
            let mut store = self.open_store(project)?;
            if let Some(mut report) = store.issue_report(*id, *number)?
                && report.doubt(label)
            {
                store.save_issue_report(*id, &report)?;
            }
        }
        Ok(())
    }
}

/// The kinds of the signals of `task` if it is in Needs review.
fn signals_of(
    store: &EventStore,
    task: &Task,
    key: &Key,
    before: &Memory,
    memory: &mut Memory,
) -> Result<Vec<SignalKind>, Error> {
    if task.state != TaskState::NeedsReview {
        return Ok(Vec::new());
    }
    let since = (task.state_event, task.state_since);
    let known = before.signals.get(key).filter(|known| known.since == since);
    let signals = if let Some(known) = known {
        known.clone()
    } else {
        let found = store.history(task.id)?.found.signals;
        let kinds = found.iter().map(|signal| signal.kind).collect();
        Signals { since, kinds }
    };
    let kinds = signals.kinds.clone();
    memory.signals.insert(key.clone(), signals);
    Ok(kinds)
}

/// What is known of the signals of the task `id` after this `error`. An event that cannot be read
/// is about this task alone, and that it needs a review is still known. Any other error can be
/// over in the next round, and until then the issue keeps the reasons that it has.
fn without_reasons(id: TaskId, error: Error) -> Result<Vec<SignalKind>, Error> {
    if matches!(error, Error::EventStore { .. }) {
        return Err(error);
    }
    tracing::error!(
        task = %id,
        error = describe(&error),
        "could not read why a task needs a review"
    );
    Ok(Vec::new())
}

#[cfg(test)]
mod tests;
