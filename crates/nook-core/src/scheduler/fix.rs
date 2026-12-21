//! Letting the agent fix what is wrong with a task, see [`crate::fix`].
//!
//! GitHub is asked again before the user sees what is wrong and after they confirmed it,
//! because the last answer can be a minute old. If GitHub does not answer, the last answer
//! counts.

use tokio::task::spawn_blocking;

use super::{Again, Scheduler};
use crate::Error;
use crate::error::describe;
use crate::event::Retry;
#[cfg(doc)]
use crate::fix::FixError;
use crate::fix::{self, Fault, FixPlan};
use crate::project::{ProjectError, ProjectName};
use crate::status;
use crate::task::{Task, TaskError, TaskId};
use crate::transition::Trigger;

impl Scheduler {
    /// Finds out what [`Scheduler::fix`] would do for a task. Asks GitHub about its pull
    /// request and starts nothing.
    ///
    /// # Errors
    ///
    /// Returns [`ProjectError::ProjectNotFound`] and [`TaskError::TaskNotFound`] if there is no such
    /// project or task, [`FixError::NothingToFix`] if nothing is wrong with the task that its
    /// agent could fix, [`FixError::BaseCommitMissing`] if there is a conflict and GitHub did
    /// not give the commit to merge, and the errors of the event store.
    ///
    /// # Panics
    ///
    /// Panics if planning panics.
    pub async fn plan_fix(&self, project: ProjectName, id: TaskId) -> Result<FixPlan, Error> {
        let this = self.clone();
        spawn_blocking(move || {
            this.ask_again(&project, id)?;
            let store = this.open_store(&project)?;
            let logs = this.0.nook.task_logs(&project, id);
            fix::plan(&status::details(&store, &logs, id)?)
        })
        .await
        .expect("planning a fix does not panic")
    }

    /// Runs the agent of a Passed or Failed task again to fix `confirmed`, which is what
    /// the user saw and confirmed, in the worktree of the task and on top of what is there.
    /// Returns the task without waiting for the agent: Preparing if a slot is free, and
    /// Queued otherwise.
    ///
    /// The agent gets `prompt` and works alone, also if the task was created interactive.
    /// `agent` defaults to that of the last run. If it changes nothing, the task is again
    /// as it was. Otherwise every gate runs.
    ///
    /// A refusal changes nothing but what is known about the pull request.
    ///
    /// # Errors
    ///
    /// Returns [`FixError::NothingToFix`] if nothing is wrong anymore,
    /// [`FixError::FaultsChanged`] if something else is wrong than `confirmed`,
    /// [`TaskError::PromptMissing`] if `prompt` is blank, and for everything else the errors of
    /// [`Scheduler::retry`].
    ///
    /// # Panics
    ///
    /// Panics if starting the fix panics.
    pub async fn fix(
        &self,
        project: ProjectName,
        id: TaskId,
        confirmed: Vec<Fault>,
        prompt: String,
        agent: Option<String>,
    ) -> Result<Task, Error> {
        let this = self.clone();
        spawn_blocking(move || {
            this.ask_again(&project, id)?;
            let logs = this.0.nook.task_logs(&project, id);
            this.run_again(&project, id, |store, history, config| {
                fix::ensure_still(&status::details(store, &logs, id)?, &confirmed)?;
                if prompt.trim().is_empty() {
                    return Err(TaskError::PromptMissing { id }.into());
                }
                let agent = config.agent(agent.as_deref().or(history.agent.as_deref()))?;
                let what: Vec<String> = confirmed.iter().map(Fault::to_string).collect();
                Ok(Again {
                    triggers: (Trigger::Fix, Trigger::FixAtLimit),
                    reason: format!("the user asked for a fix: {}", what.join("; ")),
                    retry: Retry {
                        prompt: Some(prompt.clone()),
                        agent: agent.name.clone(),
                        interactive: Some(false),
                        fix: confirmed.clone(),
                    },
                })
            })
        })
        .await
        .expect("starting a fix does not panic")
    }

    /// Asks GitHub about the pull request of the task, if it has one.
    fn ask_again(&self, project: &ProjectName, id: TaskId) -> Result<(), Error> {
        match self.ask_about(project, id) {
            Err(
                error @ (Error::Project(ProjectError::ProjectNotFound { .. })
                | Error::Task(TaskError::TaskNotFound { .. })),
            ) => Err(error),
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
