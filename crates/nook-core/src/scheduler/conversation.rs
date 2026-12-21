//! The user can start a conversation about a task that has stopped in any way: an
//! interactive agent runs in the same worktree, as a new run of the task. The user is
//! waiting, so it starts also if every slot is in use. The project then has more
//! active tasks than its limit, and no other task starts until there are fewer again.

use tokio::task::spawn_blocking;

use super::Scheduler;
use crate::Error;
#[cfg(doc)]
use crate::branch::BranchError;
use crate::branch::base_branch;
#[cfg(doc)]
use crate::config::ConfigError;
use crate::config::load_project;
use crate::conversation::{self, ConversationError};
use crate::event::{Retry, StateChanged};
#[cfg(doc)]
use crate::project::ProjectError;
use crate::project::{ProjectName, Registry};
use crate::retry::History;
#[cfg(doc)]
use crate::task::TaskError;
use crate::task::{Task, TaskId};
#[cfg(doc)]
use crate::task_git::TaskGitError;
use crate::transition::Trigger;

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
    /// Returns [`Error::DaemonStopping`] once the scheduler is closed,
    /// [`ProjectError::ProjectNotFound`] and [`TaskError::TaskNotFound`] if there is no such
    /// project or task, [`ConversationError::NoConversation`] if the task has not stopped or is
    /// closed, [`ConversationError::NeverPrepared`] if its worktree was never ready,
    /// [`ConfigError::NoInteractiveArgs`] or [`ConfigError::PromptNotPassed`] if the agent cannot
    /// run interactively or would not get the reasons, [`TaskGitError::WorktreeGone`],
    /// [`TaskGitError::NotOnTaskBranch`], and [`BranchError::BranchNotFound`] as for
    /// [`retry`](Self::retry), and the errors of
    /// [`config::load`](crate::config::load),
    /// [`Config::agent`](crate::config::Config::agent) and of the event store.
    ///
    /// # Panics
    ///
    /// Panics if starting the conversation panics.
    pub async fn start_conversation(
        &self,
        project: ProjectName,
        id: TaskId,
    ) -> Result<Task, Error> {
        let this = self.clone();
        spawn_blocking(move || this.start_conversation_now(&project, id))
            .await
            .expect("starting a conversation does not panic")
    }

    fn start_conversation_now(&self, project: &ProjectName, id: TaskId) -> Result<Task, Error> {
        let (registered, loaded) = load_project(&self.0.nook, project)?;
        let mut store = self.open_store(project)?;
        // The lock is held to the end. It is taken before `running`, and never the
        // other way round.
        let (_lock, (task, history, agent)) = self.lock_when_over(project, id, || {
            let task = store.task(id)?;
            conversation::ensure_stopped(&task)?;
            let history = History::read(&store.events(id)?);
            if !history.is_ready() {
                return Err(ConversationError::NeverPrepared { id }.into());
            }
            let agent = loaded.config.agent(history.agent.as_deref())?;
            agent.check_interactive(true)?;
            Ok((task, history, agent))
        })?;
        // Found again when the run starts.
        let repo = &registered.git_dir;
        let index = self.0.nook.task_index(project, id);
        let base = base_branch(repo, &loaded.config)?;
        history.find_worktree(repo, &task, index, &base)?;

        let mut running = self.running();
        let running = running.as_mut().ok_or(Error::DaemonStopping)?;
        // The project may have been removed while the configuration was read.
        Registry::load(&self.0.nook)?.find_by_name(project)?;
        let change = StateChanged::new(
            task.state,
            Trigger::Talk,
            "the user started a conversation".to_owned(),
        )?
        .with_retry(Retry {
            prompt: history.asked,
            agent: agent.name.clone(),
            interactive: Some(true),
            fix: Vec::new(),
        });
        let task = store.change_state(id, change)?;
        running.start(self, project, task.clone());
        Ok(task)
    }
}

#[cfg(test)]
mod tests {
    use crate::scheduler::Scheduler;
    use crate::scheduler::tests::run_again_while_the_earlier_run_ends;
    use crate::task::TaskState;

    #[tokio::test]
    async fn a_conversation_waits_for_a_run_that_has_yet_to_compare_the_refs() {
        let ask = Scheduler::start_conversation_now;
        run_again_while_the_earlier_run_ends(TaskState::Running, TaskState::Running, ask).await;
    }
}
