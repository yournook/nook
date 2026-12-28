//! A task that has ended can be rechecked: its checks run again in a slot, as a
//! new run of the task. A recheck never waits in Queued. Queued leads to
//! Preparing, which creates a worktree, and what was verified could change
//! while it waited.

use super::Scheduler;
use super::run_again::{Again, Runs};
use crate::Error;
use crate::limit::GateLimit;
use crate::project::ProjectName;
use crate::recheck;
use crate::task::{Task, TaskId};

impl Scheduler {
    /// Runs the checks of a task that has ended again, on the commit that was
    /// checked and without the agent, as a new run of the task, and returns the
    /// task, which is then Verifying, without waiting for the checks.
    ///
    /// Both `nook.toml` files are read again, except for the settings that the
    /// worktree was prepared with. A check whose result differs from an earlier
    /// run on the same commit, with the same command and environment, makes the
    /// task Needs review when it ends.
    ///
    /// If `more_time` is not empty, the gates that it names, which did not finish in
    /// the last run, get the new limits, for this task only. Only the checks without a
    /// result in the last run run again then, and the others keep theirs.
    ///
    /// If the branch [has other commits](crate::by_hand) than the recorded one, this is refused, see
    /// [`recheck_seen`](Self::recheck_seen).
    ///
    /// A refusal changes nothing, and the checks are, in this order: the task
    /// is not Needs review, Failed, or Error; a person rejected it; the branch is not where the
    /// person saw it; `more_time` names a
    /// gate that finished, or gives a limit that a `nook.toml` cannot have; it has no
    /// recorded commit; its branch is gone; its worktree is
    /// gone or not one of the repository; its worktree differs from the
    /// commit; and no slot is free. A queued task would take a slot first.
    ///
    /// # Errors
    ///
    /// Fails once the scheduler is closed, if there is no such project or task, if a
    /// check above refuses, and as [`config::load`](crate::config::load) and the event
    /// store do.
    pub async fn recheck(
        &self,
        project: ProjectName,
        id: TaskId,
        more_time: Vec<GateLimit>,
    ) -> Result<Task, Error> {
        self.recheck_seen(project, id, more_time, None).await
    }

    /// Like [`recheck`](Self::recheck), or takes over what the branch has instead of the recorded
    /// commit: the checks run on that, and it becomes the commit of the task. `seen` is the commit of
    /// the branch that the person saw, if it was not the recorded one. For that, the task can also
    /// have passed or be rejected.
    ///
    /// # Errors
    ///
    /// Fails as [`recheck`](Self::recheck) does, and if the branch is not at the commit that the
    /// person saw.
    pub async fn recheck_seen(
        &self,
        project: ProjectName,
        id: TaskId,
        more_time: Vec<GateLimit>,
        seen: Option<String>,
    ) -> Result<Task, Error> {
        self.blocking(move |this| {
            let started = this.run_again(&project, id, |task, history, _, _| {
                let found = this.new_commits(&project, task, history)?;
                if found.is_none() {
                    // Otherwise, what the task is was said about other changes.
                    recheck::ensure_recheckable(task, history)?;
                }
                recheck::ensure_seen(id, found.as_ref(), seen.as_deref())?;
                if let Some(found) = found {
                    // A recheck does not do that, and the gates would fail or pass without it.
                    if !history.is_ready() {
                        return Err(Error::other(format!(
                            "the worktree of task {id} was never ready, so no gate can run in it; \
                             retry the task instead, which goes on with the commits"
                        )));
                    }
                    if !more_time.is_empty() {
                        return Err(Error::other(format!(
                            "no gate of task {id} gets more time, because every gate has to run on \
                             the new commits"
                        )));
                    }
                    let reason = format!(
                        "the user let the gates run on what the branch has now: {}",
                        found.describe()
                    );
                    let (runs, rule) = (Runs::TakeOver(found), None);
                    return Ok(Again { reason, runs, rule });
                }
                recheck::ensure_more_time_fits(task, history, &more_time)?;
                let reason = if more_time.is_empty() {
                    "the user asked for a recheck".to_owned()
                } else {
                    let gates = more_time.iter().map(|gate| {
                        let limit = crate::limit::show(gate.timeout);
                        format!("{:?} {limit}", gate.name)
                    });
                    let gates: Vec<String> = gates.collect();
                    format!("the user gave more time: {}", gates.join(", "))
                };
                let (runs, rule) = (Runs::Checks(more_time.clone()), None);
                Ok(Again { reason, runs, rule })
            });
            if started.is_err() {
                // It can be about commits that the person cannot see yet.
                this.note_new_commits(&project, id);
            }
            started
        })
        .await
    }
}

#[cfg(test)]
mod tests;
