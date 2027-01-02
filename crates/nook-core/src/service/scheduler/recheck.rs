//! A recheck never waits in Queued. Queued leads to Preparing, which creates a worktree, and what
//! was verified could change while it waited.

use nook_protocol::limit::GateLimit;

use super::Scheduler;
use super::run_again::{Again, Runs};
use crate::Error;
use crate::records::task::{Seen, Task};
use crate::repository::project::ProjectName;
use crate::run::recheck;

impl Scheduler {
    /// Runs the checks again on the commit that was checked, without the agent, as a new run.
    /// Returns without waiting for them.
    ///
    /// Both `nook.toml` files are read again, except for the settings that the worktree was
    /// prepared with. A check whose result differs from an earlier run on the same commit, with the
    /// same command and environment, makes the task Needs review.
    ///
    /// If `more_time` is not empty, the gates that it names, which did not finish in the last run,
    /// get the new limits, for this task only. Only the checks without a result in the last run run
    /// again then.
    ///
    /// If the branch [has other commits](crate::run::by_hand) than the recorded one, this is
    /// refused, see [`recheck_seen`](Self::recheck_seen). A refusal changes nothing.
    pub async fn recheck(
        &self,
        project: ProjectName,
        seen: impl Into<Seen>,
        more_time: Vec<GateLimit>,
    ) -> Result<Task, Error> {
        self.recheck_seen(project, seen, more_time, None).await
    }

    /// Like [`recheck`](Self::recheck), or takes over what the branch has as the commit of the
    /// task. `seen` is the commit of the branch that the person saw, if it was not the recorded
    /// one. For that, the task can also have passed or be rejected.
    pub async fn recheck_seen(
        &self,
        project: ProjectName,
        task_seen: impl Into<Seen>,
        more_time: Vec<GateLimit>,
        seen: Option<String>,
    ) -> Result<Task, Error> {
        let task_seen = task_seen.into();
        let id = task_seen.task;
        self.blocking(move |this| {
            let started = this.run_again(&project, id, |task, history, _, _| {
                task_seen.ensure_still(task)?;
                let found = task.by_hand.as_deref().cloned();
                recheck::ensure_checkable(task, history, &more_time)?;
                recheck::ensure_seen(id, found.as_ref(), seen.as_deref())?;
                if let Some(found) = found {
                    let reason = format!(
                        "the user let the gates run on what the branch has now: {}",
                        found.describe()
                    );
                    return Ok(Again {
                        reason,
                        runs: Runs::TakeOver(found),
                    });
                }
                let reason = if more_time.is_empty() {
                    "the user asked for a recheck".to_owned()
                } else {
                    let gates = more_time.iter().map(|gate| {
                        let limit = nook_protocol::limit::show(gate.timeout);
                        format!("{:?} {limit}", gate.name)
                    });
                    let gates: Vec<String> = gates.collect();
                    format!("the user gave more time: {}", gates.join(", "))
                };
                Ok(Again {
                    reason,
                    runs: Runs::Checks(more_time.clone()),
                })
            });
            if started.is_err() {
                this.note_new_commits(&project, id);
            }
            started
        })
        .await
    }
}

#[cfg(test)]
mod tests;
