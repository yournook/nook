//! Making tasks of the issues with the label of a project, and dropping or changing those
//! that have not started when their issue does.
//!
//! What to do comes only from what GitHub said last and from the tasks, so a step that a
//! crash cut short is done in the next round. A task that a person made from an issue is
//! never dropped or changed here, but the issue gets no other one.
//!
//! Anyone can write an issue in a public repository, and the agent does what it says. So
//! only the issue of a member of the repository gets a task here. Any other is left out, and
//! a person can read it and start it.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use super::issues::Reading;
use super::{Round, detail_of};
use crate::Error;
use crate::config::load_project;
use crate::environment::Environment;
use crate::error::describe;
use crate::event::{IssueChange, StateChanged};
use crate::github::{GitHub, is_member};
use crate::issue::Issue;
use crate::issue::answer::{named, read_named};
use crate::issue::known::{
    IssueRef, IssueSync, KnownIssue, KnownIssueState, KnownIssues, LeftOut, NAMED,
};
use crate::project::ProjectName;
use crate::scheduler::request::{ByLabel, last_task_of};
use crate::scheduler::{NewTask, Scheduler, Work};
use crate::task::{Task, TaskId, TaskState};
use crate::transition::Trigger;

impl Scheduler {
    /// Reads the issues with the label of `project` now, also if its settings do not turn
    /// that on, and does with its tasks what follows from it. Returns how far the issues
    /// are read, and the tasks that were made or changed.
    ///
    /// # Errors
    ///
    /// Fails if there is no such project, if its settings cannot be read, and if the event
    /// store fails. Why GitHub could not be asked is in the [`IssueSync`].
    pub async fn sync_issues(&self, project: ProjectName) -> Result<(IssueSync, Vec<Task>), Error> {
        self.blocking(move |this| {
            let (registered, loaded) = load_project(&this.0.nook, &project)?;
            let label = loaded.config.issue_label;
            let _alone = this.follow_issues_alone();
            let mut round = Round {
                scheduler: this,
                project: &project,
                repo: &registered.git_dir,
                store: this.open_store(&project)?,
                log_tries: &mut HashMap::new(),
            };
            let mut touched = BTreeSet::new();
            // The texts of new issues come one round later, some at a time. The limit is for
            // issues that change all the time.
            for number in 1.. {
                let Some(mut reading) = round.start_reading(Ok(Some(label.clone())))? else {
                    break;
                };
                reading.read_all(&this.0.environment);
                touched.extend(round.finish(&mut reading)?);
                if reading.is_complete() || number > 2 + reading.count() / NAMED {
                    break;
                }
            }
            let sync = round.store.issue_sync()?;
            let tasks = touched.into_iter().map(|id| round.store.task(id));
            let tasks = tasks.collect::<Result<_, _>>()?;
            Ok((sync.unwrap_or_else(|| IssueSync::new(label)), tasks))
        })
        .await
    }

    /// Makes the task that `nook run --issue` makes of `issue`, whose last task is `last`.
    fn request_from(
        &self,
        project: &ProjectName,
        issue: Issue,
        last: Option<&Task>,
    ) -> Result<Task, Error> {
        let work = Work::Prompt(issue.text());
        let new = NewTask {
            issue: Some(issue),
            ..NewTask::new(project.clone(), work)
        };
        let last_task = last.map(|task| task.id);
        self.request_now(new, Some(&ByLabel { last_task }))
    }
}

impl Round<'_> {
    /// Does what follows from `reading` if it lacks nothing, and keeps it. Returns the tasks
    /// that were made or changed.
    pub(super) fn finish(&mut self, reading: &mut Reading) -> Result<Vec<TaskId>, Error> {
        let touched = if reading.has_failed() {
            Ok(Vec::new())
        } else {
            self.follow_label(reading)
        };
        reading.save(&mut self.store)?;
        touched
    }

    fn follow_label(&mut self, reading: &mut Reading) -> Result<Vec<TaskId>, Error> {
        let Reading {
            repository,
            known,
            sync,
            ..
        } = reading;
        let label = &sync.label;
        let tasks = self.store.tasks()?;
        let mut touched = Vec::new();
        let mut left_out = Vec::new();
        let mut leave_out = |issue: &KnownIssue, reason| {
            left_out.push(LeftOut {
                number: issue.number,
                title: issue.title.clone(),
                reason,
            });
        };
        let mut ready = Vec::new();
        for issue in known.settled() {
            let before = last_task_of(&tasks, issue.number);
            let last = match before {
                Some(task) => Some(self.follow_issue(task, issue, label)?),
                None => None,
            };
            touched.extend(
                { last.iter() }
                    .filter(|now| Some(*now) != before)
                    .map(|now| now.id),
            );
            let wants_task = { last.as_ref() }.is_none_or(|last| last.issue_change.lost_label);
            if !wants_task || !issue.belongs_to(label) || issue.current().is_none() {
                continue;
            }
            if is_member(&issue.author_role) {
                ready.push(issue);
            } else {
                let KnownIssue { number, author, .. } = issue;
                let reason = format!(
                    "{author}, who wrote it, is no member of the repository; \
                     read it, and start it with `nook run --issue {number}`"
                );
                leave_out(issue, reason);
            }
        }
        let github = GitHub {
            environment: &self.scheduler.0.environment,
            repository,
        };
        let blockers = Blockers::ask(&github, known, label, &ready);
        for issue in ready {
            let Some(current) = issue.current() else {
                continue;
            };
            if let Some(reason) = blockers.reason(issue) {
                leave_out(issue, reason);
                continue;
            }
            let last = last_task_of(&tasks, issue.number);
            match { self.scheduler }.request_from(self.project, current, last) {
                Ok(task) => touched.push(task.id),
                Err(error) => {
                    let reason = format!("its task could not be created: {}", describe(&error));
                    leave_out(issue, reason);
                }
            }
        }
        sync.left_out = left_out;
        Ok(touched)
    }

    /// Takes over into `task`, the last one of `issue`, what GitHub says about the issue.
    /// Returns the task as it is then.
    fn follow_issue(
        &mut self,
        task: &Task,
        issue: &KnownIssue,
        label: &str,
    ) -> Result<Task, Error> {
        let known = task.issue_change;
        let current = issue.current();
        let lost_label = known.lost_label || !issue.has_label(label);
        let change = if task.state.is_closed() {
            // Nobody looks after it any more. Only another task depends on the label.
            IssueChange {
                lost_label,
                ..known
            }
        } else {
            let is_same = |current: &Issue| {
                { task.issue.as_ref() }.is_some_and(|before| has_same_text(before, current))
            };
            IssueChange {
                state: issue.state,
                lost_label,
                has_new_text: { current.as_ref() }
                    .map_or(known.has_new_text, |current| !is_same(current)),
            }
        };
        let is_ours = task.by_label && task.has_never_started();
        let only_text = IssueChange {
            has_new_text: true,
            ..IssueChange::default()
        };
        if is_ours
            && change == only_text
            && is_member(&issue.author_role)
            && let Some(current) = current
        {
            self.store.update_issue(task.id, current)?;
            return self.store.task(task.id);
        }
        if change != known {
            self.store.record_issue_change(task.id, change)?;
        }
        if is_ours && change != IssueChange::default() {
            let number = issue.number;
            let reason = match issue.state {
                KnownIssueState::Closed => format!("issue #{number} was closed"),
                KnownIssueState::Gone => format!("issue #{number} was deleted or moved"),
                KnownIssueState::Open if lost_label => {
                    format!("issue #{number} lost the label {label:?}")
                }
                // The text of a member was taken over above.
                KnownIssueState::Open => format!(
                    "the text of issue #{number} changed, and its author is no member of the \
                     repository any more"
                ),
            };
            self.drop_unstarted(task.id, reason)?;
        }
        self.store.task(task.id)
    }

    /// Drops the task `id` because of `reason`, unless it has started meanwhile. It has
    /// nothing in git yet.
    fn drop_unstarted(&mut self, id: TaskId, reason: String) -> Result<(), Error> {
        let change = StateChanged::new(TaskState::Queued, Trigger::Drop, reason)?;
        if let Err(error) = self.store.change_state(id, change) {
            let has_started = !self.store.task(id)?.has_never_started();
            return if has_started { Ok(()) } else { Err(error) };
        }
        self.scheduler.0.ended.send_replace(());
        Ok(())
    }
}

fn has_same_text(one: &Issue, other: &Issue) -> bool {
    (&one.title, &one.body) == (&other.title, &other.body)
}

/// What is known of the issues that block others.
struct Blockers<'a> {
    known: &'a KnownIssues,
    label: &'a str,
    /// What GitHub said about those that are not certainly open, by the repository if it is
    /// another one. One that it did not show is missing.
    asked: HashMap<IssueRef, KnownIssueState>,
}

impl<'a> Blockers<'a> {
    /// Asks GitHub for the blockers of `issues`, which are in the repository of `github`,
    /// as far as `known` does not say that one is open.
    fn ask(
        github: &GitHub<'_>,
        known: &'a KnownIssues,
        label: &'a str,
        issues: &[&KnownIssue],
    ) -> Self {
        let is_open = |blocker: &IssueRef| known.is_open(blocker, label);
        let mut unknown: BTreeMap<Option<&str>, BTreeSet<u64>> = BTreeMap::new();
        for issue in issues {
            if !issue.blockers().any(is_open) {
                for blocker in issue.blockers() {
                    let numbers = unknown.entry(blocker.repository.as_deref()).or_default();
                    numbers.insert(blocker.number);
                }
            }
        }
        let mut asked = HashMap::new();
        for (repository, numbers) in unknown {
            let numbers: Vec<u64> = numbers.into_iter().collect();
            for numbers in numbers.chunks(NAMED) {
                let states = states_of(
                    github.environment,
                    repository.unwrap_or(github.repository),
                    numbers,
                );
                asked.extend(states.into_iter().map(|(number, state)| {
                    let repository = repository.map(str::to_owned);
                    (IssueRef { repository, number }, state)
                }));
            }
        }
        Self {
            known,
            label,
            asked,
        }
    }

    /// Why `issue` cannot be worked on yet, or `None` if every blocker is closed.
    fn reason(&self, issue: &KnownIssue) -> Option<String> {
        let names = |blockers: Vec<&IssueRef>| {
            let names: Vec<_> = blockers.iter().map(ToString::to_string).collect();
            (!names.is_empty()).then(|| names.join(", "))
        };
        let is_open = |blocker: &&IssueRef| {
            self.known.is_open(blocker, self.label)
                || self.asked.get(blocker) == Some(&KnownIssueState::Open)
        };
        if let Some(open) = names(issue.blockers().filter(is_open).collect()) {
            return Some(format!("it is blocked by {open}"));
        }
        let is_unclear = |blocker: &&IssueRef| !self.asked.contains_key(blocker);
        let unclear = names(issue.blockers().filter(is_unclear).collect())?;
        Some(format!(
            "it depends on {unclear}, and GitHub does not say whether that is a closed issue"
        ))
    }
}

/// What became of the issues `numbers` of `repository`, as far as GitHub shows them.
fn states_of(
    environment: &Environment,
    repository: &str,
    numbers: &[u64],
) -> Vec<(u64, KnownIssueState)> {
    let github = GitHub {
        environment,
        repository,
    };
    let read = { github.ask(&[named(numbers)]) }
        .and_then(|mut answers| read_named(&mut answers, repository, numbers));
    match read {
        Ok(issues) => { issues.into_iter() }
            .filter_map(|(number, issue)| Some((number, issue?.state)))
            .collect(),
        Err(error) => {
            let error = detail_of(error);
            tracing::warn!(repository, error, "could not read what blocks an issue");
            Vec::new()
        }
    }
}
