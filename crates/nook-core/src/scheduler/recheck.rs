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
    /// A refusal changes nothing, and the checks are, in this order: the task
    /// is not Needs review, Failed, or Error; a person rejected it; `more_time` names a
    /// gate that finished, or gives a limit that a `nook.toml` cannot have; it has no
    /// recorded commit; its branch is gone or points elsewhere; its worktree is
    /// gone or not one of the repository; its worktree differs from the
    /// commit; and no slot is free. A queued task would take a slot first.
    ///
    /// # Errors
    ///
    /// Fails once the scheduler is closed, if there is no such project or task, if a
    /// check above refuses, and as [`config::load`](crate::config::load) and the event
    /// store do.
    ///
    /// # Panics
    ///
    /// Panics if rechecking the task panics.
    pub async fn recheck(
        &self,
        project: ProjectName,
        id: TaskId,
        more_time: Vec<GateLimit>,
    ) -> Result<Task, Error> {
        self.blocking(move |this| {
            this.run_again(&project, id, |task, history, _, _| {
                recheck::ensure_recheckable(task, history)?;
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
                let runs = Runs::Checks(more_time.clone());
                Ok(Again { reason, runs })
            })
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use tokio::runtime::Handle;

    use crate::project::ProjectName;
    use crate::scheduler::Scheduler;
    use crate::scheduler::tests::run_again_while_the_earlier_run_ends;
    use crate::task::TaskState;

    #[tokio::test]
    async fn a_recheck_waits_for_a_run_that_has_yet_to_compare_the_refs() {
        let ask = |scheduler: &Scheduler, project: &ProjectName, id| {
            Handle::current().block_on(scheduler.recheck(project.clone(), id, Vec::new()))
        };
        run_again_while_the_earlier_run_ends(TaskState::Verifying, TaskState::Verifying, ask).await;
    }
}
