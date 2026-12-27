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
use crate::config::load_project;
use crate::error::describe;
use crate::event::{Event, NotDropped, PullRequest};
use crate::github::GitHub;
use crate::lock::ProjectLock;
use crate::project::ProjectName;
use crate::pull_request::closing::{self as rules, Asked, Heard, Verdict};
use crate::pull_request::{self, AppliedRule};
use crate::scheduler::{Pushing, Scheduler};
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
    /// How often in a row that was put off.
    tries: u32,
}

/// What came of a drop that a rule asked for.
enum Tried {
    /// The task was dropped, or no rule asks for it anymore.
    Over,
    /// The drop would have had to wait for this.
    Busy(&'static str),
}

impl Round<'_> {
    /// Records the refusals that could not be recorded before. That needs no answer of GitHub, and
    /// is done also while something runs in the task.
    pub(super) fn record_refusals(&self) {
        let project = self.project;
        for (id, left) in self.scheduler.unrecorded_refusals(project) {
            match self.scheduler.leave_it(project, id, left) {
                // Without the task, the project was removed and made again.
                Ok(()) | Err(Error::TaskNotFound { .. }) => {
                    self.scheduler.change_put_offs(project, |known| {
                        known.about(project, id).forget_refusal();
                    });
                }
                Err(error) => {
                    let error = describe(&error);
                    tracing::error!(task = %id, error, "could not record why it was not dropped");
                }
            }
        }
    }

    /// Forgets what kept the rules from deciding about tasks that are not in `waiting` anymore.
    pub(super) fn forget_put_offs<'a>(&self, waiting: impl Iterator<Item = &'a Waiting>) {
        let waiting: Vec<TaskId> = waiting.map(|waiting| waiting.task.id).collect();
        let project = self.project;
        self.scheduler
            .change_put_offs(project, |known| known.keep(project, &waiting));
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
        // The task does not know yet that the drop was refused.
        let unrecorded = self.scheduler.unrecorded_refusals(self.project);
        if unrecorded.iter().any(|(refused, _)| *refused == id) {
            return Ok(());
        }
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
        let turn = self.scheduler.change_put_offs(self.project, |known| {
            let put_off = known.about(self.project, id);
            put_off.unread = unread;
            match &next {
                Some(Verdict::Drop(rule)) => put_off.is_asked_by(rule),
                None if put_off.unread.is_some() => put_off.may_be_asked_by_issue(),
                _ => put_off.forget_drop(),
            }
            put_off.turn()
        });
        match (next, turn) {
            (Some(Verdict::Ask(left)), _) => self.scheduler.leave_it(self.project, id, left)?,
            (Some(Verdict::Drop(rule)), Some(tries)) => {
                self.to_drop.push(ToDrop { id, rule, tries });
            }
            _ => {}
        }
        Ok(())
    }

    /// Drops one of the tasks for which a rule said so in this round. One that was put off before
    /// comes after the others, so that it keeps none from its turn.
    pub(super) fn drop_one(&mut self) {
        let next = { self.to_drop.drain(..) }.min_by_key(|to_drop| to_drop.tries);
        if let Some(ToDrop { id, rule, .. }) = next {
            self.scheduler.drop_by_rule(self.project, id, rule);
        }
    }

    /// Lets the tasks start that Nook queued by itself, if they can. Nothing else says that no rule
    /// [holds one back](Task::held_by_rule) anymore, because this round has heard that none asks for
    /// its drop, or because its pull request is open again.
    pub(super) fn start_queued_by_nook(&self) -> Result<(), Error> {
        let tasks = self.store.tasks()?;
        if tasks.iter().any(|task| task.queued_by().is_some()) {
            self.scheduler.start_queued_of_now(self.project);
        }
        Ok(())
    }
}

impl Scheduler {
    /// Drops the task `id` if a rule still says so. In the last answer of GitHub, that was `rule`.
    ///
    /// GitHub can take a minute to answer, so it is asked while nothing is held that a person could
    /// wait for. What the drop needs is then taken only if all of it is free at once. If not, the
    /// answer would be old by the time it is, so the next round asks again.
    ///
    /// Only what a person has to solve is left to one. Every other error counts as one that can
    /// be over the next time, also if Nook does not know it: a drop that is given up for a typo
    /// in a file would never be tried again, and one that is tried in vain costs little and stays
    /// in sight.
    pub(super) fn drop_by_rule(&self, project: &ProjectName, id: TaskId, mut rule: AppliedRule) {
        let tried = self.rule_now(project, id).and_then(|now| {
            let Some(now) = now else {
                // The next round takes in what is different.
                return Ok(Tried::Over);
            };
            rule.clone_from(&now);
            self.drop_if_free(project, id, now)
        });
        let failed = tried.as_ref().err().map(describe);
        if let Some(why) = &failed {
            tracing::warn!(task = %id, %rule, error = why, "could not drop the task");
        }
        let why = failed.unwrap_or_default();
        let refused = matches!(tried, Err(Error::Refused { .. })).then(|| NotDropped {
            rule: rule.clone(),
            why: why.clone(),
            refused: true,
        });
        // It can name a commit that nobody else knows of.
        let unrecorded = refused.and_then(|left| {
            let error = self.leave_it(project, id, left.clone()).err()?;
            Some((left, error))
        });
        self.change_put_offs(project, |known| {
            let put_off = known.about(project, id);
            match tried {
                Ok(Tried::Busy(with)) => put_off.wait(rule, with),
                Ok(Tried::Over) | Err(Error::Refused { .. }) => put_off.forget_drop(),
                Err(_) => put_off.fail(rule, &why),
            }
            if let Some((left, error)) = unrecorded {
                put_off.refuse(left, &error);
            }
        });
    }

    /// Drops the task `id` for `rule` if nothing else goes on that the drop would have to wait for.
    fn drop_if_free(
        &self,
        project: &ProjectName,
        id: TaskId,
        rule: AppliedRule,
    ) -> Result<Tried, Error> {
        let (registered, loaded) = load_project(&self.0.nook, project)?;
        let mut store = self.open_store(project)?;
        let _pushing = match Pushing::new(self, project, id) {
            Err(Error::PushInProgress { .. }) => {
                return Ok(Tried::Busy("the task is being pushed"));
            }
            pushing => pushing?,
        };
        let lock = self.0.nook.project_lock(project);
        let dropped = {
            // Held until the new state is recorded, as when a person drops it.
            let Some(_lock) = ProjectLock::try_acquire(&lock)? else {
                let with = "Nook is making or removing another worktree of the project";
                return Ok(Tried::Busy(with));
            };
            // Only a holder of the lock starts another run.
            if !self.is_over(project, id)? {
                return Ok(Tried::Busy("the last run of the task is not over yet"));
            }
            self.closing(project, id, &loaded, |teardown| {
                let place = worktree::Place {
                    lock: &lock,
                    repo: &registered.git_dir,
                    index: self.0.nook.task_index(project, id),
                    loaded: &loaded,
                    teardown,
                };
                worktree::drop_by_rule(&mut store, &place, id, rule)
            })
        };
        self.after_closing(project, matches!(dropped, Ok(Some(_))));
        if let Some(ended) = dropped? {
            tracing::info!(task = %id, reason = ended.task.reason, "dropped the task");
        }
        Ok(Tried::Over)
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

    /// Leaves the task `id` to a person, unless one has decided already. Somebody can talk to its
    /// agent by now, which decides nothing.
    pub(super) fn leave_it(
        &self,
        project: &ProjectName,
        id: TaskId,
        left: NotDropped,
    ) -> Result<(), Error> {
        let number = left.rule.pull_request;
        let mut store = self.open_store(project)?;
        store.record_if(id, vec![Event::NotDropped(left)], |task| {
            task.is_undecided_on(number)
        })
    }
}
