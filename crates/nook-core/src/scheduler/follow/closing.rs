//! Doing what a rule says about a pull request that was closed without a merge, see
//! [`crate::pull_request::closing`].
//!
//! A round drops at most one task of a project, and only after it has followed everything else,
//! because a teardown can take long. Right before that, GitHub is asked once more about this pull
//! request alone: since the round asked, somebody can have opened it again or taken the label
//! away.

use std::time::SystemTime;

use super::answers::Question;
use super::{Round, detail_of};
use crate::Error;
use crate::error::describe;
use crate::event::{Event, NotDropped, PullRequest};
use crate::github::GitHub;
use crate::project::ProjectName;
use crate::pull_request::closing::{self as rules, Asked, Heard, Verdict};
use crate::pull_request::{self, AppliedRule};
use crate::scheduler::Scheduler;
use crate::task::{Task, TaskId};
use crate::worktree;

/// A task whose pull request was closed, and about which nobody has decided.
pub(super) struct Waiting {
    pub(super) task: Task,
    pub(super) pull_request: PullRequest,
    pub(super) asked: Asked,
}

/// A task that a rule drops at the end of the round.
pub(super) struct ToDrop {
    id: TaskId,
    rule: AppliedRule,
    /// How often in a row that did not work.
    failures: u32,
}

impl Round<'_> {
    /// Forgets what kept the rules from deciding about tasks that are not in `waiting` anymore.
    pub(super) fn forget_put_offs<'a>(&self, waiting: impl Iterator<Item = &'a Waiting>) {
        let waiting: Vec<TaskId> = waiting.map(|waiting| waiting.task.id).collect();
        let mut put_offs = self.scheduler.put_offs();
        put_offs.retain(|(project, id), _| project != self.project || waiting.contains(id));
    }

    /// Takes in what GitHub said to `question` about each of `closed`, or why it said nothing.
    pub(super) fn follow_closed(
        &mut self,
        closed: &[Waiting],
        question: Question,
        heard: Result<Vec<Result<Heard, Error>>, String>,
        last_answer: Option<SystemTime>,
    ) -> Result<(), Error> {
        let heard: Vec<Result<Heard, String>> = match heard {
            Ok(heard) => { heard.into_iter() }
                .map(|heard| heard.map_err(detail_of))
                .collect(),
            Err(detail) => closed.iter().map(|_| Err(detail.clone())).collect(),
        };
        for (known, heard) in closed.iter().zip(heard) {
            let Waiting {
                task, pull_request, ..
            } = known;
            let lost = match heard {
                Ok(Heard::Closed(verdicts)) => {
                    self.follow_rules(known, question, &verdicts)?;
                    continue;
                }
                // It is followed as before, for which the rest is needed too.
                Ok(Heard::Changed) => {
                    let asked = self.scheduler.ask_for_status(self.project, task.id);
                    self.scheduler.read_job_ends_later(self.project, task.id)?;
                    asked.err().map(detail_of)
                }
                Err(detail) => Some(detail),
            };
            if let Some(detail) = lost {
                self.lost(task, pull_request, last_answer, &detail)?;
            }
        }
        Ok(())
    }

    /// Does what the `verdicts` about a pull request say that is still closed. A drop waits for
    /// [`Self::drop_one`].
    fn follow_rules(
        &mut self,
        known: &Waiting,
        question: Question,
        verdicts: &[Result<Verdict, Error>],
    ) -> Result<(), Error> {
        let id = known.task.id;
        let task = self.store.task(id)?;
        let Some(closing) = &task.closing else {
            return Ok(());
        };
        if task.pull_request_unreachable.is_some()
            && let Some(status) = task.pull_request_status.clone()
        {
            // What it said last is true again.
            self.record_status(&task, status, false, question)?;
        }
        let next = closing.next(verdicts).cloned();
        let unread = verdicts.iter().find_map(|verdict| verdict.as_ref().err());
        let unread = unread.zip(known.asked.issue).map(|(error, issue)| {
            let why = describe(error);
            format!("Nook could not read how issue #{issue} was closed, and asks again: {why}")
        });
        let turn = {
            let mut put_offs = self.scheduler.put_offs();
            let put_off = put_offs.entry((self.project.clone(), id)).or_default();
            put_off.unread = unread;
            if !matches!(next, Some(Verdict::Drop(_))) {
                put_off.forget_drop();
            }
            put_off.turn()
        };
        match (next, turn) {
            (Some(Verdict::Ask(left)), _) => self.scheduler.leave_it(self.project, id, left)?,
            (Some(Verdict::Drop(rule)), Some(failures)) => {
                self.to_drop.push(ToDrop { id, rule, failures });
            }
            _ => {}
        }
        Ok(())
    }

    /// Drops one of the tasks for which a rule said so in this round. One that failed before
    /// comes after the others, so that it keeps none from its turn.
    pub(super) fn drop_one(&mut self) -> Result<(), Error> {
        let next = { self.to_drop.drain(..) }.min_by_key(|to_drop| to_drop.failures);
        next.map_or(Ok(()), |ToDrop { id, rule, .. }| {
            self.scheduler.drop_by_rule(self.project, id, rule)
        })
    }
}

impl Scheduler {
    /// Drops the task `id` if a rule still says so. In the last answer of GitHub, that was `rule`.
    ///
    /// Only what a person has to solve is left to one. Every other error counts as one that can
    /// be over the next time, also if Nook does not know it: a drop that is given up for a typo
    /// in a file would never be tried again, and one that is tried in vain costs little and stays
    /// in sight.
    pub(super) fn drop_by_rule(
        &self,
        project: &ProjectName,
        id: TaskId,
        mut rule: AppliedRule,
    ) -> Result<(), Error> {
        let dropped = self.drop_with(project, id, |store, place| {
            worktree::drop_by_rule(store, place, id, || {
                let now = self.rule_now(project, id)?;
                if let Some(now) = &now {
                    rule.clone_from(now);
                }
                Ok(now)
            })
        });
        let failed = match dropped {
            Ok(dropped) => {
                // If it was not, the next round takes in what is different.
                if dropped.is_some() {
                    tracing::info!(task = %id, %rule, "dropped the task");
                }
                None
            }
            Err(error) => {
                let why = describe(&error);
                tracing::warn!(task = %id, %rule, error = why, "could not drop the task");
                if matches!(error, Error::Refused { .. }) {
                    let refused = true;
                    self.leave_it(project, id, NotDropped { rule, why, refused })?;
                    None
                } else {
                    let what = "but Nook could not drop the task yet, and tries again";
                    Some(format!("{rule}, {what}: {why}"))
                }
            }
        };
        let mut put_offs = self.put_offs();
        let known = put_offs.entry((project.clone(), id)).or_default();
        match failed {
            Some(why) => known.fail(why),
            None => known.forget_drop(),
        }
        Ok(())
    }

    /// Asks GitHub which rule drops the task `id` now, if one does.
    fn rule_now(&self, project: &ProjectName, id: TaskId) -> Result<Option<AppliedRule>, Error> {
        let task = self.open_store(project)?.task(id)?;
        let repository = { task.pull_request.as_ref() }.and_then(pull_request::repository_with);
        let (Some(asked), Some(closing), Some(repository)) =
            (Asked::of(&task), &task.closing, repository)
        else {
            return Ok(None);
        };
        let github = GitHub {
            environment: &self.0.environment,
            repository: &repository,
        };
        let asked = [asked];
        let mut answers = github.ask(&[rules::ask(&asked)])?;
        let mut verdicts = Vec::new();
        for heard in rules::read(&mut answers, &asked)? {
            if let Heard::Closed(said) = heard? {
                verdicts = said;
            }
        }
        if let Some(verdict) = closing.next(&verdicts) {
            return Ok(match verdict {
                Verdict::Drop(rule) => Some(rule.clone()),
                Verdict::Ask(_) => None,
            });
        }
        // What could not be read may be what drops it.
        let unread: Result<Vec<Verdict>, Error> = verdicts.into_iter().collect();
        unread.map(|_| None)
    }

    /// Leaves the task `id` to a person, unless one has decided already.
    pub(super) fn leave_it(
        &self,
        project: &ProjectName,
        id: TaskId,
        left: NotDropped,
    ) -> Result<(), Error> {
        let number = left.rule.pull_request;
        let mut store = self.open_store(project)?;
        store.record_if(id, vec![Event::NotDropped(left)], |task| {
            task.waits_for_a_rule_on(number)
        })
    }
}
