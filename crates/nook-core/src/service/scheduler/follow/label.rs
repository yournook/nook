//! Making tasks of the issues with the label of a project, and dropping or changing those
//! that have not started when their issue does.
//!
//! What to do comes only from what GitHub said last and from the tasks, so a step that a
//! crash cut short is done in the next round. A task that a person made from an issue is
//! never dropped or changed here, but the issue gets no other one.
//!
//! Anyone can write an issue in a public repository, and the agent does what it says. So
//! the issue of anybody but a member of the repository is left out until a person has
//! [agreed](crate::records::issue::agreement) to its text, and only that text reaches an agent.

use std::cmp::Reverse;
use std::collections::{BTreeSet, HashMap};

use nook_protocol::event::{Event, IssueChange, StateChanged};

use super::Round;
use super::blockers::{Blockers, circles, followed};
use super::issues::Reading;
use super::priority::priority_of;
use crate::Error;
use crate::records::config::load_project;
use crate::records::issue::Issue;
use crate::records::issue::agreement;
use crate::records::issue::agreement::Agreement;
use crate::records::issue::known::{IssueRef, IssueSync, KnownIssue, KnownIssueState, LeftOut};
use crate::records::prompt::ensure_fits;
use crate::records::queue::Priority;
use crate::records::task::{Task, TaskId};
use crate::records::transition::Trigger;
use crate::repository::github::GitHub;
use crate::repository::project::ProjectName;
use crate::service::scheduler::request::{ByLabel, last_task_of};
use crate::service::scheduler::{NewTask, Scheduler, Work};
use crate::system::error::describe;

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
            let _alone = this.follow_issues_alone(&project);
            let mut round = Round {
                scheduler: this,
                project: &project,
                repo: &registered.git_dir,
                // It keeps the issues, also before the first task.
                store: this.0.stores.create(&project)?,
                log_tries: &mut HashMap::new(),
            };
            let mut touched = BTreeSet::new();
            if let Some(mut reading) = round.start_reading(Ok(Some(labels.clone())))? {
                reading.read_all(&this.0.environment);
                touched.extend(round.finish(&mut reading)?);
                touched.extend(round.read_texts(&mut reading)?);
            }
            let sync = round.store.issue_sync()?;
            let tasks = touched.into_iter().map(|id| round.store.task(id));
            let tasks: Vec<Task> = tasks.collect::<Result<_, _>>()?;
            Ok((sync.unwrap_or_else(|| IssueSync::new(labels.task)), tasks))
        })
        .await
    }

    /// Makes the task that `nook run --issue` makes of `issue`, but it waits for what blocks
    /// the issue, has the `priority` that the labels of the issue mean, and runs with the agent
    /// that `[github.issues]` names.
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
    /// Does what follows from `reading`, whose list is read. The texts of new issues come one
    /// round later, but if there are more than fit into its first request, all of them come then.
    /// Returns the tasks that were made or changed.
    pub(super) fn finish(&mut self, reading: &mut Reading) -> Result<Vec<TaskId>, Error> {
        let has_many_new = reading.has_many_new();
        let mut touched = self.follow_and_save(reading)?;
        if has_many_new {
            touched.extend(self.read_texts(reading)?);
        }
        Ok(touched)
    }

    /// Reads all texts that are missing, and does what follows after each request, so that a
    /// failure or a crash loses only the last one. It ends also if issues change all the time,
    /// because an issue comes with its text and is not asked for again. A later change is for the
    /// next list.
    fn read_texts(&mut self, reading: &mut Reading) -> Result<Vec<TaskId>, Error> {
        let mut touched = Vec::new();
        while reading.read_more(&self.scheduler.0.environment) {
            touched.extend(self.follow_and_save(reading)?);
        }
        Ok(touched)
    }

    /// Does what follows from `reading` if it lacks nothing, and keeps it.
    fn follow_and_save(&mut self, reading: &mut Reading) -> Result<Vec<TaskId>, Error> {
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
        let agreed = self.store.agreed_issues()?;
        let mut touched = Vec::new();
        let mut waiting = Vec::new();
        let mut left_out = Vec::new();
        let mut leave_out = |issue: &KnownIssue, reason| {
            left_out.push(LeftOut {
                number: issue.number,
                title: issue.title.clone(),
                reason,
                needs_agreement: false,
            });
        };
        let mut ready = Vec::new();
        for issue in known.settled() {
            let agreement = { issue.current() }.map(|current| {
                agreement::of(&issue.author_role, &current, agreed.get(&issue.number))
            });
            let before = last_task_of(&tasks, issue.number);
            let last = match before {
                Some(task) => {
                    let task = self.follow_issue(task, issue, label, agreement)?;
                    Some(self.follow_priority(task, issue, labels)?)
                }
                None => None,
            };
            touched.extend(
                { last.iter() }
                    .filter(|now| Some(*now) != before)
                    .map(|now| now.id),
            );
            if !wants_task_after(last.as_ref()) || !issue.belongs_to(label) {
                continue;
            }
            match agreement {
                Some(agreement) if agreement.is_enough() => ready.push(issue),
                Some(agreement) => waiting.push(waits_for_agreement(issue, agreement)),
                // Its text is not read yet.
                None => {}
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
        sync.no_tasks = self.leave_all_if_git_is_too_old(&mut ready);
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
        waiting.append(&mut left_out);
        sync.left_out = waiting;
        Ok(touched)
    }

    /// Empties `ready`, the issues that get a task, if Git is too old for one, and returns why.
    /// So it is said once and not for each issue. Settings that cannot be read are said for each
    /// one.
    fn leave_all_if_git_is_too_old(&self, ready: &mut Vec<&KnownIssue>) -> Option<String> {
        if ready.is_empty() {
            return None;
        }
        let (_, loaded) = load_project(&self.scheduler.0.nook, self.project).ok()?;
        let too_old = self.scheduler.ensure_git(&loaded.config).err()?;
        ready.clear();
        Some(describe(&too_old))
    }

    /// Takes over into `task`, the last one of `issue`, what GitHub says about the issue. The
    /// `agreement` is that about its present text, once that is read. Returns the task as it
    /// is then.
    fn follow_issue(
        &mut self,
        task: &Task,
        issue: &KnownIssue,
        label: &str,
        agreement: Option<Agreement>,
    ) -> Result<Task, Error> {
        let known = task.issue_change.clone();
        let current = issue.current();
        let lost_label = known.lost_label || !issue.has_label(label);
        let mut change = if task.state.is_closed() {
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
                { task.issue.as_ref() }.is_some_and(|before| before.has_text_of(current))
            };
            IssueChange {
                state: issue.state,
                lost_label,
                has_new_text: { current.as_ref() }
                    .map_or(known.has_new_text, |current| !is_same(current)),
                new_blockers,
                lost_blockers,
                needs_agreement: false,
            }
        };
        let only_text = IssueChange {
            has_new_text: true,
            ..IssueChange::default()
        };
        // What a person wrote for the task stays, and they are told that the issue changed.
        let keeps_text = task.has_own_prompt && change == only_text;
        let is_ours = task.by_label && task.never_ran() && !keeps_text;
        let mut too_long = None;
        if is_ours && change == only_text {
            if agreement.is_some_and(Agreement::is_enough)
                && let Some(current) = current
            {
                too_long = ensure_fits([], &current.text()).err();
                if too_long.is_none() {
                    self.store.update_issue(task.id, current)?;
                    return self.store.task(task.id);
                }
            }
            // The issue gets another task once an agent can have its text.
            change.needs_agreement = true;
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
                // A text that may reach an agent was taken over above.
                KnownIssueState::Open => too_long.map_or_else(
                    || {
                        format!(
                            "the text of issue #{number} changed, and nobody has agreed to the \
                             new one"
                        )
                    },
                    |error| format!("the text of issue #{number} changed: {}", describe(&error)),
                ),
            };
            self.drop_unstarted(task, change, reason)?;
        } else if change != known {
            self.store.record_issue_change(task.id, change)?;
        }
        self.store.task(task.id)
    }

    /// Drops `task` because of `reason`, which tells the `change` of its issue, unless it is in
    /// another state by now or a person has written what it is asked, which the next round looks
    /// at. It has nothing in git yet.
    pub(super) fn drop_unstarted(
        &mut self,
        task: &Task,
        change: IssueChange,
        reason: String,
    ) -> Result<(), Error> {
        let state = StateChanged::new(task.state, Trigger::Drop, reason)?;
        let dropped = vec![Event::IssueChanged(change), Event::StateChanged(state)];
        self.store.record_if(task.id, dropped, |now| {
            let seen = (task.state_event, task.has_own_prompt);
            (now.state_event, now.has_own_prompt) == seen
        })?;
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

/// Whether an issue whose last task is `last` gets a new one.
fn wants_task_after(last: Option<&Task>) -> bool {
    last.is_none_or(|last| last.issue_change.lost_label || last.issue_change.needs_agreement)
}

/// Says that `issue` has no task until a person agrees to its text.
fn waits_for_agreement(issue: &KnownIssue, agreement: Agreement) -> LeftOut {
    let KnownIssue { number, author, .. } = issue;
    let why = if agreement == Agreement::Outdated {
        "its text is not the one that you agreed to".to_owned()
    } else {
        format!("{author}, who wrote it, is no member of the repository")
    };
    LeftOut {
        number: *number,
        title: issue.title.clone(),
        reason: format!("{why}; read it and agree to it with `nook issue agree {number}`"),
        needs_agreement: true,
    }
}
