//! Letting the agent fix what is wrong with a task, see [`crate::fix`].
//!
//! GitHub is asked again before the user sees what is wrong and after they confirmed it,
//! because the last answer can be a minute old. If GitHub does not answer, the last answer
//! counts.

use super::Scheduler;
use super::run_again::{Again, GoesOn, Runs};
use crate::Error;
use crate::error::describe;
use crate::event::Retry;
use crate::fix::{self, Fault, FixPlan};
use crate::project::ProjectName;
use crate::prompt::ensure_fits;
use crate::status;
use crate::task::{Task, TaskId};
use crate::transition::Trigger;

impl Scheduler {
    /// Finds out what [`Scheduler::fix`] would do for a task. Asks GitHub about its pull
    /// request and starts nothing.
    ///
    /// # Errors
    ///
    /// Fails if there is no such project or task, if nothing is wrong with the task that
    /// its agent could fix, if there is a conflict and GitHub did not give the commit to
    /// merge, and as the event store does.
    pub async fn plan_fix(&self, project: ProjectName, id: TaskId) -> Result<FixPlan, Error> {
        self.blocking(move |this| {
            this.ask_again(&project, id)?;
            let store = this.open_store(&project)?;
            let logs = this.0.nook.task_logs(&project, id);
            fix::plan(&status::details(&store, &logs, id)?)
        })
        .await
    }

    /// Runs the agent of a task that can be fixed again to fix `confirmed`, which is what
    /// the user saw and confirmed, in the worktree of the task and on top of what is there.
    /// Returns the task without waiting for the agent: Preparing if a slot is free, and
    /// Queued otherwise.
    ///
    /// The agent gets `prompt`, with what the user wrote that no agent got and that is not in it,
    /// and works alone, also if the task was created interactive.
    /// `agent` defaults to that of the last run. If it changes nothing, the task is again
    /// as it was. Otherwise every gate runs.
    ///
    /// A refusal changes nothing but what is known about the pull request.
    ///
    /// # Errors
    ///
    /// Fails if nothing is wrong anymore, if something else is wrong than `confirmed`, if
    /// `prompt` is blank or too long for an agent, and as [`Scheduler::retry`] does.
    pub async fn fix(
        &self,
        project: ProjectName,
        id: TaskId,
        confirmed: Vec<Fault>,
        prompt: String,
        agent: Option<String>,
    ) -> Result<Task, Error> {
        self.blocking(move |this| {
            this.ask_again(&project, id)?;
            let logs = this.0.nook.task_logs(&project, id);
            this.run_again(&project, id, |_, history, store, config| {
                fix::ensure_still(&status::details(store, &logs, id)?, &confirmed)?;
                if prompt.trim().is_empty() {
                    return Err(Error::other("the prompt is empty"));
                }
                let agent = config.agent(agent.as_deref().or(history.agent()))?;
                let what: Vec<String> = confirmed.iter().map(Fault::to_string).collect();
                let prompt = fix::with_added(&prompt, history.undelivered.prompts());
                ensure_fits([], &prompt)?;
                let retry = Retry {
                    prompt: Some(prompt),
                    agent: agent.name.clone(),
                    interactive: false,
                    fix: confirmed.clone(),
                };
                Ok(Again {
                    reason: format!("the user asked for a fix: {}", what.join("; ")),
                    runs: Runs::Agent(retry, (Trigger::Fix, Trigger::FixAtLimit), GoesOn::No),
                })
            })
        })
        .await
    }

    /// Asks GitHub about the pull request of the task, if it has one.
    fn ask_again(&self, project: &ProjectName, id: TaskId) -> Result<(), Error> {
        match self.ask_about(project, id) {
            Err(error @ (Error::ProjectNotFound { .. } | Error::TaskNotFound { .. })) => Err(error),
            Err(error) => {
                tracing::warn!(
                    project = project.as_str(),
                    task = %id,
                    error = describe(&error),
                    "could not ask GitHub about the pull request again"
                );
                Ok(())
            }
            Ok(()) => Ok(()),
        }
    }
}
