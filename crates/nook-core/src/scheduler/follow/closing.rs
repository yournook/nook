//! Doing what a rule says about a pull request that was closed without a merge, see
//! [`crate::pull_request::closing`].

use super::Round;
use crate::Error;
use crate::error::describe;
use crate::event::{Event, NotDropped, PullRequest};
use crate::project::ProjectName;
use crate::pull_request::AppliedRule;
use crate::pull_request::closing::{Verdict, Verdicts};
use crate::scheduler::Scheduler;
use crate::task::{Task, TaskId};
use crate::worktree::DroppedBy;

impl Round<'_> {
    /// Does what the `verdicts` about the pull requests of `tasks` say. What the same answer of
    /// GitHub says about their state is recorded already, so nothing happens to a task whose pull
    /// request is open again.
    pub(super) fn follow_rules(
        &mut self,
        tasks: &[(Task, PullRequest)],
        verdicts: Result<Verdicts, Error>,
    ) -> Result<(), Error> {
        let verdicts = verdicts.unwrap_or_else(|error| {
            self.warn_about_rules(&error);
            Vec::new()
        });
        let mut readable = Vec::new();
        for (number, verdict) in verdicts {
            match verdict {
                Ok(verdict) => readable.push((number, verdict)),
                Err(error) => self.warn_about_rules(&error),
            }
        }
        for (known, pull_request) in tasks {
            let number = pull_request.number;
            let task = self.store.task(known.id)?;
            let Some(closing) = &task.closing else {
                continue;
            };
            // One in each round, so that a rule whose drop was only put off comes before the next.
            let next = readable
                .iter()
                .find(|(about, verdict)| *about == number && !closing.has_left(verdict.rule()));
            let (scheduler, project) = (self.scheduler, self.project);
            match next.map(|(_, verdict)| verdict.clone()) {
                Some(Verdict::Ask(left)) => scheduler.leave_it(project, task.id, left)?,
                Some(Verdict::Drop(rule)) => scheduler.drop_by_rule(project, task.id, rule)?,
                None => {}
            }
        }
        Ok(())
    }

    /// The task needs a person anyway, because its pull request is closed.
    fn warn_about_rules(&self, error: &Error) {
        tracing::warn!(
            project = self.project.as_str(),
            error = describe(error),
            "could not read what the rules need about a closed pull request"
        );
    }
}

impl Scheduler {
    /// Drops the task `id` as `rule` says. If that is refused, a person has to decide.
    pub(super) fn drop_by_rule(
        &self,
        project: &ProjectName,
        id: TaskId,
        rule: AppliedRule,
    ) -> Result<(), Error> {
        let Err(error) = self.drop_now(project, id, DroppedBy::Rule(rule.clone())) else {
            tracing::info!(task = %id, %rule, "dropped the task");
            return Ok(());
        };
        let why = describe(&error);
        tracing::warn!(task = %id, %rule, error = why, "could not drop the task");
        // The next round tries these again.
        if matches!(error, Error::PushInProgress { .. }) || self.is_not_about_task(&error) {
            return Ok(());
        }
        self.leave_it(project, id, NotDropped { rule, why })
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
