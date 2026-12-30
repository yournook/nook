//! What the issues that block others are to the tasks of those.
//!
//! A blocker with a task is done when its task is. Of any other one GitHub says what became
//! of it. So it is asked for by its number, unless it is certainly open.
//!
//! Issues that block each other in a circle would make tasks wait forever. Nook leaves what
//! their tasks wait for as it was, and tells the user which issues they are.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use nook_protocol::dependency::{Blocker, BlockerStatus, circle, describe_circle};

use super::{Round, detail_of};
use crate::Error;
use crate::records::config::load_project;
use crate::records::issue::answer::{head, named, read_head, read_named};
use crate::records::issue::known::{IssueRef, KnownIssue, KnownIssueState, KnownIssues, NAMED};
use crate::records::task::{Task, TaskId, TaskState};
use crate::repository::github::GitHub;
use crate::service::scheduler::request::last_task_of;

/// What is known of the issues that block others.
pub(super) struct Blockers<'a> {
    known: &'a KnownIssues,
    label: &'a str,
    /// What GitHub said about those that it was asked for.
    asked: HashMap<IssueRef, BlockerStatus>,
}

impl<'a> Blockers<'a> {
    pub(super) fn new(known: &'a KnownIssues, label: &'a str) -> Self {
        Self {
            known,
            label,
            asked: HashMap::new(),
        }
    }

    /// The issues that block `issue`, whose task had those in `before`. It is `None` if
    /// GitHub has to be asked for one of them.
    pub(super) fn of(
        &self,
        issue: &KnownIssue,
        before: &[Blocker],
        tasks: &[Task],
    ) -> Option<Vec<Blocker>> {
        let blocker = |issue: &IssueRef| {
            let status = self.status(issue, before, tasks)?;
            let issue = issue.clone();
            Some(Blocker { issue, status })
        };
        issue.blockers().map(blocker).collect()
    }

    fn status(
        &self,
        issue: &IssueRef,
        before: &[Blocker],
        tasks: &[Task],
    ) -> Option<BlockerStatus> {
        let last = last_task_of(tasks, issue.number).filter(|_| issue.repository.is_none());
        let of_task = |task: &Task| BlockerStatus::Task { task: task.id };
        if let Some(task) = last.filter(|task| !was_given_up(task)) {
            return Some(of_task(task));
        }
        let status = if self.known.is_open(issue, self.label) {
            BlockerStatus::Open
        } else {
            // The commit of the first time has the change, so it is not asked for again.
            let is_completed = |before: &&Blocker| {
                before.issue == *issue && matches!(before.status, BlockerStatus::Completed { .. })
            };
            let completed = before.iter().find(is_completed);
            { completed.map(|before| &before.status) }
                .or_else(|| self.asked.get(issue))?
                .clone()
        };
        // Somebody gave up the task of an issue that is still to be done. Only they know what
        // comes next, unless the issue lost its label.
        let given_up = last.filter(|task| !task.issue_change.lost_label);
        Some(match (status, given_up) {
            (BlockerStatus::Open, Some(task)) => of_task(task),
            (status, _) => status,
        })
    }

    /// Asks GitHub for the blockers of `issues` that are not known, each with what its task
    /// had before. `base` is the base branch of the project, in the repository of `github`.
    pub(super) fn ask(
        &mut self,
        github: &GitHub<'_>,
        base: &str,
        issues: &[(&KnownIssue, &[Blocker])],
        tasks: &[Task],
    ) {
        let mut unknown = Vec::new();
        for (issue, before) in issues {
            let is_unknown = |blocker: &&IssueRef| self.status(blocker, before, tasks).is_none();
            unknown.extend(issue.blockers().filter(is_unknown));
        }
        self.asked.extend(ask_for(github, Some(base), unknown));
    }
}

/// Asks GitHub what became of `issues`, which have no task. `base` is the base branch of the
/// repository of `github`, if its commit is wanted for those that are done.
fn ask_for<'a>(
    github: &GitHub<'_>,
    base: Option<&str>,
    issues: impl IntoIterator<Item = &'a IssueRef>,
) -> HashMap<IssueRef, BlockerStatus> {
    let mut by_repository: BTreeMap<Option<&str>, BTreeSet<u64>> = BTreeMap::new();
    for issue in issues {
        let numbers = by_repository.entry(issue.repository.as_deref());
        numbers.or_default().insert(issue.number);
    }
    let mut asked = HashMap::new();
    for (repository, numbers) in by_repository {
        let numbers: Vec<u64> = numbers.into_iter().collect();
        let github = GitHub {
            repository: repository.unwrap_or(github.repository),
            ..*github
        };
        let base = base.filter(|_| repository.is_none());
        for numbers in numbers.chunks(NAMED) {
            for (number, status) in statuses_of(&github, base, numbers) {
                let repository = repository.map(str::to_owned);
                asked.insert(IssueRef { repository, number }, status);
            }
        }
    }
    asked
}

/// Whether somebody gave up `task`, so that it does not do what its issue asks for.
fn was_given_up(task: &Task) -> bool {
    matches!(task.state, TaskState::Cleaned | TaskState::Dropped)
}

/// What became of the issues `numbers` in the repository of `github`, which have no task. The
/// change of one that is done is in the `base` branch, if they are in that repository.
fn statuses_of(
    github: &GitHub<'_>,
    base: Option<&str>,
    numbers: &[u64],
) -> Vec<(u64, BlockerStatus)> {
    let repository = github.repository;
    let parts: Vec<_> = { [named(numbers)].into_iter() }
        .chain(base.map(head))
        .collect();
    let read = github.ask(&parts).and_then(|mut answers| {
        let issues = read_named(&mut answers, repository, numbers)?;
        let base_commit = base.map(|_| read_head(&mut answers, repository));
        Ok((issues, base_commit.transpose()?.flatten()))
    });
    let (issues, base_commit) = match read {
        Ok(read) => read,
        Err(error) => {
            let why = detail_of(error);
            let status = |&number| (number, BlockerStatus::Unreadable { why: why.clone() });
            return numbers.iter().map(status).collect();
        }
    };
    let status = |issue: Option<KnownIssue>| match issue.map(|issue| issue.state) {
        Some(KnownIssueState::Open) => BlockerStatus::Open,
        Some(KnownIssueState::Closed) => BlockerStatus::Completed {
            base_commit: base_commit.clone(),
        },
        Some(KnownIssueState::NotPlanned) => BlockerStatus::NotPlanned,
        Some(KnownIssueState::Gone) | None => BlockerStatus::Unreadable {
            why: "GitHub does not show it".to_owned(),
        },
    };
    { issues.into_iter() }
        .map(|(number, issue)| (number, status(issue)))
        .collect()
}

/// The open issues with `label` that block each other in a circle, by their numbers, and the
/// circle that each one is in.
pub(super) fn circles(known: &KnownIssues, label: &str) -> BTreeMap<u64, String> {
    let open: BTreeMap<u64, Vec<u64>> = { known.settled() }
        .filter(|issue| issue.belongs_to(label))
        .map(|issue| {
            let here = { issue.blockers() }.filter(|blocker| blocker.repository.is_none());
            (issue.number, here.map(|blocker| blocker.number).collect())
        })
        .collect();
    let needs_of = |number| open.get(&number).cloned().unwrap_or_default();
    let mut circles = BTreeMap::new();
    for (&number, needs) in &open {
        if circles.contains_key(&number) {
            continue;
        }
        if let Some(around) = circle(number, needs, needs_of) {
            let text = describe_circle(&around, |number| format!("#{number}"));
            circles.extend(around.into_iter().map(|number| (number, text.clone())));
        }
    }
    circles
}

impl Round<'_> {
    /// The base branch of the project.
    pub(super) fn base_branch(&self) -> Result<String, Error> {
        let (_, loaded) = load_project(&self.scheduler.0.nook, self.project)?;
        Ok(loaded.base_branch().to_owned())
    }

    /// Lets the tasks that have not started wait for what blocks their issues now, but not
    /// for those that `skips` names. Returns those that changed, and the circles in which
    /// tasks would wait for each other, whose tasks stay as they are.
    pub(super) fn follow_blockers(
        &mut self,
        blockers: &Blockers<'_>,
        skips: &BTreeMap<u64, String>,
    ) -> Result<(Vec<TaskId>, Vec<String>), Error> {
        let tasks = self.store.tasks()?;
        let mut left = Vec::new();
        for (issue, task) in followed(blockers.known, &tasks) {
            if skips.contains_key(&issue.number) {
                continue;
            }
            // It is `None` if a person closed a task meanwhile, which the next round sees.
            let now = blockers.of(issue, &task.blocked_by, &tasks);
            left.extend({ now.filter(|now| *now != task.blocked_by) }.map(|now| (task.id, now)));
        }
        let mut touched = Vec::new();
        // One that is refused can be right once another one does not wait anymore.
        loop {
            let (mut refused, mut circles) = (Vec::new(), Vec::new());
            let count = left.len();
            for (id, now) in left {
                if let Some(circle) = self.store.record_blockers(id, now.clone())? {
                    circles.push(circle);
                    refused.push((id, now));
                } else {
                    touched.push(id);
                }
            }
            if refused.len() == count {
                return Ok((touched, circles));
            }
            left = refused;
        }
    }
}

/// The issues whose last task still follows what blocks them, with that task.
pub(super) fn followed<'a>(
    known: &'a KnownIssues,
    tasks: &'a [Task],
) -> impl Iterator<Item = (&'a KnownIssue, &'a Task)> {
    // Without its last text, not all of what blocks an issue is known.
    let is_read = |issue: &&KnownIssue| issue.current().is_some();
    known.settled().filter(is_read).filter_map(|issue| {
        let last = last_task_of(tasks, issue.number)?;
        last.follows_blockers().then_some((issue, last))
    })
}
