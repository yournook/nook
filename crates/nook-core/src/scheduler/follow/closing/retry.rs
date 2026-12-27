//! Doing a task again because of a [comment](crate::pull_request::RETRY) on its closed pull
//! request. It is the [fix](crate::fix) that a person can confirm, with the text of the comment.

use std::cell::Cell;

use super::{BEING_PUSHED, LOCKED, NOT_OVER, Tried};
use crate::Error;
use crate::config::Config;
use crate::event::Retry;
use crate::fix;
use crate::lock::ProjectLock;
use crate::project::ProjectName;
use crate::pull_request::AppliedRule;
use crate::pull_request::closing::{Verdict, done_again};
use crate::scheduler::next_start::ensure_works_alone;
use crate::scheduler::run_again::{Again, GoesOn, Runs};
use crate::scheduler::{Pushing, Scheduler};
use crate::status::{self, TaskDetails};
use crate::task::history::History;
use crate::task::{Task, TaskId};
use crate::transition::Trigger;

impl Scheduler {
    /// Lets the agent do the task `id` again for `rule`, or lets it wait for a slot, if nothing else
    /// goes on that this would have to wait for.
    ///
    /// Refuses if only a person can go on with the task, or if the comment is too long.
    pub(in crate::scheduler::follow) fn retry_if_free(
        &self,
        project: &ProjectName,
        id: TaskId,
        rule: &AppliedRule,
    ) -> Result<Tried, Error> {
        let _pushing = match Pushing::new(self, project, id) {
            Err(Error::PushInProgress { .. }) => return Ok(Tried::Busy(BEING_PUSHED)),
            pushing => pushing?,
        };
        // A teardown can hold it for minutes. If it is taken only after this, the retry waits.
        if ProjectLock::try_acquire(&self.0.nook.project_lock(project))?.is_none() {
            return Ok(Tried::Busy(LOCKED));
        }
        let logs = self.0.nook.task_logs(project, id);
        let instead = Cell::new(None);
        let started = self.run_again_if_over(project, id, |task, history, store, config| {
            if let Some(tried) = before_retry(task, rule) {
                instead.set(Some(tried));
                return Err(Error::other("something else comes before the comment"));
            }
            if let Some(why) = task.why_not_again() {
                return Err(Error::refused(why));
            }
            by_the_comment(&status::details(store, &logs, id)?, history, config, rule)
        });
        if let Some(tried) = instead.into_inner() {
            return Ok(tried);
        }
        match started {
            Err(Error::RunNotOver { .. }) => Ok(Tried::Busy(NOT_OVER)),
            started => {
                let reason = started?.reason;
                tracing::info!(task = %id, reason, "a comment had the task done again");
                Ok(Tried::Over)
            }
        }
    }
}

/// What comes of the retry of `task` for `rule` without a try, if something else happened to the
/// task by now or comes first.
fn before_retry(task: &Task, rule: &AppliedRule) -> Option<Tried> {
    let next = task.next_rule(&[Ok(Verdict::Again(rule.clone()))]);
    let is_wanted =
        task.waits_for_a_rule_on(rule.pull_request) && matches!(next, Some(Verdict::Again(_)));
    if !is_wanted {
        return Some(Tried::Over);
    }
    let starts = task.planned_start().is_some() || task.is_queued_by_nook();
    starts.then_some(Tried::Busy("Nook starts the task by itself first"))
}

/// The run for `rule` of the task of `details`.
fn by_the_comment(
    details: &TaskDetails,
    history: &History,
    config: &Config,
    rule: &AppliedRule,
) -> Result<Again, Error> {
    let agent = config.agent(history.agent())?;
    ensure_works_alone(agent, history)?;
    let (faults, prompt) = fix::by_comment(details, history.as_of, rule)?;
    let retry = Retry {
        prompt: Some(prompt),
        agent: agent.name.clone(),
        interactive: false,
        fix: faults,
    };
    Ok(Again {
        reason: done_again(rule),
        runs: Runs::Agent(retry, (Trigger::Fix, Trigger::FixAtLimit), GoesOn::No),
        rule: Some(Box::new(rule.clone())),
    })
}
