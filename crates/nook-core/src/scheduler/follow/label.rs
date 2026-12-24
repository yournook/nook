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

use std::cmp::Reverse;
use std::collections::{BTreeSet, HashMap};

use super::Round;
use super::blockers::{Blockers, circles, followed};
use super::issues::Reading;
use super::priority::priority_of;
use crate::Error;
use crate::config::load_project;
use crate::error::describe;
use crate::event::{Event, IssueChange, StateChanged};
use crate::github::{GitHub, is_member};
use crate::issue::Issue;
use crate::issue::known::{IssueRef, IssueSync, KnownIssue, KnownIssueState, LeftOut, NAMED};
use crate::project::ProjectName;
use crate::queue::Priority;
use crate::scheduler::request::{ByLabel, last_task_of};
use crate::scheduler::{NewTask, Scheduler, Work};
use crate::task::{Task, TaskId};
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
            let labels = loaded.config.issue_labels;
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
                let Some(mut reading) = round.start_reading(Ok(Some(labels.clone())))? else {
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
            Ok((sync.unwrap_or_else(|| IssueSync::new(labels.task)), tasks))
        })
        .await
    }

    /// Makes the task that `nook run --issue` makes of `issue`, but it waits for what blocks
    /// the issue, and has the `priority` that the labels of the issue mean.
    fn request_from(
        &self,
        project: &ProjectName,
        issue: Issue,
        priority: Priority,
        by_label: &ByLabel,
    ) -> Result<Task, Error> {
        let work = Work::Prompt(issue.text());
        let new = NewTask {
            issue: Some(issue),
            priority,
            ..NewTask::new(project.clone(), work)
        };
        self.request_now(new, Some(by_label))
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
            labels,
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
                Some(task) => {
                    let task = self.follow_issue(task, issue, label)?;
                    Some(self.follow_priority(task, issue, labels)?)
                }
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
        let circles = circles(known, label);
        ready.retain(|issue| {
            let circle = circles.get(&issue.number);
            if let Some(circle) = circle {
                leave_out(issue, format!("it would wait for itself: {circle}"));
            }
            circle.is_none()
        });
        // Each one takes a free slot as soon as it is made.
        ready.sort_by_key(|issue| Reverse(priority_of(issue, labels)));
        let tasks = self.store.tasks()?;
        let github = GitHub {
            environment: &self.scheduler.0.environment,
            repository,
        };
        let mut blockers = Blockers::new(known, label);
        let wanted = { ready.iter() }.map(|&issue| (issue, &[][..])).chain(
            followed(known, &tasks).map(|(issue, task)| (issue, task.blocked_by.as_slice())),
        );
        let wanted: Vec<_> = wanted.collect();
        if !wanted.is_empty() {
            blockers.ask(&github, &self.base_branch()?, &wanted, &tasks);
        }
        for issue in ready {
            let blocked_by = blockers.of(issue, &[], &tasks);
            let (Some(current), Some(blocked_by)) = (issue.current(), blocked_by) else {
                continue;
            };
            let by_label = ByLabel {
                last_task: last_task_of(&tasks, issue.number).map(|task| task.id),
                blocked_by,
            };
            let priority = priority_of(issue, labels);
            let made = { self.scheduler }.request_from(self.project, current, priority, &by_label);
            match made {
                Ok(task) => touched.push(task.id),
                Err(error) => {
                    let reason = format!("its task could not be created: {}", describe(&error));
                    leave_out(issue, reason);
                }
            }
        }
        // After that, because a blocker can have got its task only now.
        let (changed, refused) = self.follow_blockers(&blockers, &circles)?;
        if !changed.is_empty() {
            self.scheduler.start_queued_of_now(self.project);
        }
        touched.extend(changed);
        let circles: BTreeSet<String> = circles.into_values().chain(refused).collect();
        sync.circles = circles.into_iter().collect();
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
        let known = task.issue_change.clone();
        let current = issue.current();
        let lost_label = known.lost_label || !issue.has_label(label);
        let change = if task.state.is_closed() {
            // Nobody looks after it any more. Only another task depends on the label.
            IssueChange {
                lost_label,
                ..known.clone()
            }
        } else {
            let (new_blockers, lost_blockers) = if task.follows_blockers() {
                (Vec::new(), Vec::new())
            } else if task.by_label && current.is_some() {
                other_blockers(task, issue)
            } else {
                (known.new_blockers.clone(), known.lost_blockers.clone())
            };
            let is_same = |current: &Issue| {
                { task.issue.as_ref() }.is_some_and(|before| has_same_text(before, current))
            };
            IssueChange {
                state: issue.state,
                lost_label,
                has_new_text: { current.as_ref() }
                    .map_or(known.has_new_text, |current| !is_same(current)),
                new_blockers,
                lost_blockers,
            }
        };
        let is_ours = task.by_label && task.never_ran();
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
            self.store.record_issue_change(task.id, change.clone())?;
        }
        if is_ours && change != IssueChange::default() {
            let number = issue.number;
            let reason = match issue.state {
                KnownIssueState::Closed | KnownIssueState::NotPlanned => {
                    format!("issue #{number} was closed")
                }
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
            self.drop_unstarted(task, reason)?;
        }
        self.store.task(task.id)
    }

    /// Drops `task` because of `reason`, unless it is in another state by now, which the next
    /// round looks at. It has nothing in git yet.
    fn drop_unstarted(&mut self, task: &Task, reason: String) -> Result<(), Error> {
        let change = StateChanged::new(task.state, Trigger::Drop, reason)?;
        let dropped = vec![Event::StateChanged(change)];
        self.store
            .record_if(task.id, dropped, |now| now.state_event == task.state_event)?;
        self.scheduler.0.ended.send_replace(());
        Ok(())
    }
}

/// The issues that block `issue` only since `task` started, and those that did then and do
/// not any more.
fn other_blockers(task: &Task, issue: &KnownIssue) -> (Vec<IssueRef>, Vec<IssueRef>) {
    let before = || task.blocked_by.iter().map(|blocker| &blocker.issue);
    let new = { issue.blockers() }.filter(|now| !before().any(|before| before == *now));
    let lost = before().filter(|before| !issue.blockers().any(|now| now == *before));
    (new.cloned().collect(), lost.cloned().collect())
}

fn has_same_text(one: &Issue, other: &Issue) -> bool {
    (&one.title, &one.body) == (&other.title, &other.body)
}
