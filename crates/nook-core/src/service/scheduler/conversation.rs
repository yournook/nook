//! Starting a conversation about a task that has stopped. The user is waiting, so it starts also if
//! every slot is in use. It takes none, also while its gates run.

use nook_protocol::event::Retry;

use super::Scheduler;
use super::run_again::{Again, Runs};
use crate::Error;
use crate::records::conversation;
use crate::records::task::{Seen, Task};
use crate::repository::project::ProjectName;

impl Scheduler {
    /// Returns the task, which is then Running, without waiting for the agent. When the
    /// conversation ends, a task that was Passed is Passed again at once, with the decision it had,
    /// if nothing changed.
    ///
    /// The agent is that of the last run, in a new session of its own. Both `nook.toml` files are
    /// read again, except for the settings that the worktree was prepared with. A refusal changes
    /// nothing.
    pub async fn start_conversation(
        &self,
        project: ProjectName,
        seen: impl Into<Seen>,
    ) -> Result<Task, Error> {
        let seen = seen.into();
        let id = seen.task;
        self.blocking(move |this| {
            this.run_again(&project, id, |task, history, _, config| {
                seen.ensure_still(task)?;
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
                    interactive: true,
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
mod tests;
