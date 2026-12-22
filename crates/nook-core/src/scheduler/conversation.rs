//! The user can start a conversation about a task that has stopped in any way: an
//! interactive agent runs in the same worktree, as a new run of the task. The user is
//! waiting, so it starts also if every slot is in use. The project then has more
//! active tasks than its limit, and no other task starts until there are fewer again.

use super::Scheduler;
use super::run_again::{Again, Runs};
use crate::Error;
use crate::conversation;
use crate::event::Retry;
use crate::project::ProjectName;
use crate::task::{Task, TaskId};

impl Scheduler {
    /// Starts a conversation about a task that has stopped: its agent runs
    /// interactively in the worktree of the task, as a new run of it, and is first told
    /// why the task stopped. Returns the task, which is then Running, without waiting
    /// for the agent.
    ///
    /// It starts also if every slot is in use. When it ends, the changes are committed
    /// and checked as after every agent. A task that was Passed is Passed again at
    /// once, with the decision it had, if nothing changed.
    ///
    /// The agent is that of the last run, in a new session of its own. Both `nook.toml`
    /// files are read again when the run starts, except for the settings that the
    /// worktree was prepared with.
    ///
    /// A refusal changes nothing.
    ///
    /// # Errors
    ///
    /// Fails once the scheduler is closed, if there is no such project or task, if the
    /// task has not stopped or is closed, if its worktree was never ready, if the agent
    /// cannot run interactively or would not get the reasons, if the worktree or the
    /// branch is not as [`retry`](Self::retry) needs it, and as
    /// [`config::load`](crate::config::load),
    /// [`Config::agent`](crate::config::Config::agent), and the event store do.
    ///
    /// # Panics
    ///
    /// Panics if starting the conversation panics.
    pub async fn start_conversation(
        &self,
        project: ProjectName,
        id: TaskId,
    ) -> Result<Task, Error> {
        self.blocking(move |this| {
            this.run_again(&project, id, |task, history, _, config| {
                conversation::ensure_stopped(task)?;
                if !history.is_ready() {
                    return Err(Error::other(format!(
                        "the worktree of task {id} was never ready, so there is nothing to talk \
                         about yet; retry the task instead"
                    )));
                }
                let agent = config.agent(history.agent())?;
                agent.check_interactive(true)?;
                let retry = Retry {
                    prompt: history.asked().map(str::to_owned),
                    agent: agent.name.clone(),
                    interactive: Some(true),
                    fix: Vec::new(),
                };
                Ok(Again {
                    reason: "the user started a conversation".to_owned(),
                    runs: Runs::Conversation(retry),
                })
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
    async fn a_conversation_waits_for_a_run_that_has_yet_to_compare_the_refs() {
        let ask = |scheduler: &Scheduler, project: &ProjectName, id| {
            Handle::current().block_on(scheduler.start_conversation(project.clone(), id))
        };
        run_again_while_the_earlier_run_ends(TaskState::Running, TaskState::Running, ask).await;
    }
}
