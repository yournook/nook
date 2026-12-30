//! Letting the agent fix what is wrong with a task, see [`crate::run::fix`].
//!
//! GitHub is asked again before the user sees what is wrong and after they confirmed it,
//! because the last answer can be a minute old. If GitHub does not answer, the last answer
//! counts.

use nook_protocol::event::Retry;

use super::Scheduler;
use super::run_again::{Again, GoesOn, Runs};
use crate::Error;
use crate::records::config::Config;
use crate::records::status::{self, TaskDetails};
use crate::records::task::history::History;
use crate::records::task::{Task, TaskId};
use crate::records::transition::Trigger;
use crate::repository::project::ProjectName;
use crate::run::fix::{self, Fault, FixPlan};
use crate::system::error::describe;

/// What [`Scheduler::fix`] is asked for.
pub(super) struct Confirmed {
    pub(super) faults: Vec<Fault>,
    pub(super) prompt: String,
    pub(super) as_of: u64,
    pub(super) agent: Option<String>,
}

impl Scheduler {
    /// Finds out what [`Scheduler::fix`] would do for a task, with room in the text for `adds`
    /// more bytes. Asks GitHub about its pull request and starts nothing.
    ///
    /// # Errors
    ///
    /// Fails if there is no such project or task, if nothing is wrong with the task that
    /// its agent could fix, if there is a conflict and GitHub did not give the commit to
    /// merge, and as the event store does.
    pub async fn plan_fix(
        &self,
        project: ProjectName,
        id: TaskId,
        adds: usize,
    ) -> Result<FixPlan, Error> {
        self.blocking(move |this| {
            this.ask_again(&project, id)?;
            let store = this.open_store(&project)?;
            let logs = this.0.nook.task_logs(&project, id);
            let as_of = |_: &Task, history: &History| history.as_of;
            let (details, as_of) = status::details_and(&store, &logs, id, as_of)?;
            fix::plan(&details, as_of, adds)
        })
        .await
    }

    /// Runs the agent of a task that can be fixed again to fix `faults`, which is what
    /// the user saw and confirmed, in the worktree of the task and on top of what is there.
    /// Returns the task without waiting for the agent: Preparing if a slot is free, and
    /// Queued otherwise.
    ///
    /// The agent gets `prompt`, with what the user wrote after the event `as_of` that no agent
    /// got. That is the last one that the plan with this text knew. What is older was in the plan,
    /// so it is missing only if the user took it out.
    /// The agent works alone, also if the task was created interactive.
    /// `agent` defaults to that of the last run. If it changes nothing, the task is again
    /// as it was. Otherwise every gate runs.
    ///
    /// A refusal changes nothing but what is known about the pull request.
    ///
    /// # Errors
    ///
    /// Fails if nothing is wrong anymore, if something else is wrong than `faults`, if
    /// `prompt` is blank or too long for an agent, and as [`Scheduler::retry`] does.
    pub async fn fix(
        &self,
        project: ProjectName,
        id: TaskId,
        faults: Vec<Fault>,
        prompt: String,
        as_of: u64,
        agent: Option<String>,
    ) -> Result<Task, Error> {
        let confirmed = Confirmed {
            faults,
            prompt,
            as_of,
            agent,
        };
        self.blocking(move |this| {
            this.ask_again(&project, id)?;
            let logs = this.0.nook.task_logs(&project, id);
            this.run_again(&project, id, |_, history, store, config| {
                by_the_user(
                    &status::details(store, &logs, id)?,
                    history,
                    config,
                    &confirmed,
                )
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

/// The run that the user asks for if they fix the task of `details` as they `confirmed`.
pub(super) fn by_the_user(
    details: &TaskDetails,
    history: &History,
    config: &Config,
    confirmed: &Confirmed,
) -> Result<Again, Error> {
    let Confirmed {
        faults,
        prompt,
        as_of,
        agent,
    } = confirmed;
    fix::ensure_still(details, faults)?;
    if prompt.trim().is_empty() {
        return Err(Error::other("the prompt is empty"));
    }
    let agent = config.agent(agent.as_deref().or(history.agent()))?;
    let what: Vec<String> = faults.iter().map(Fault::to_string).collect();
    let prompt = fix::with_added(prompt, history.undelivered.after(*as_of))?;
    let retry = Retry {
        prompt: Some(prompt),
        agent: agent.name.clone(),
        interactive: false,
        fix: faults.clone(),
    };
    Ok(Again {
        reason: format!("the user asked for a fix: {}", what.join("; ")),
        runs: Runs::Agent(retry, (Trigger::Fix, Trigger::FixAtLimit), GoesOn::No),
    })
}
