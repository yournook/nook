//! A task that failed or ended in an error can be retried: its agent runs again in
//! the same worktree, as a new run of the task. A retry waits in Queued like a new
//! task. Unlike a new one, it then already has a worktree and a branch.

use super::Scheduler;
use super::run_again::{Again, GoesOn, Runs};
use crate::Error;
use crate::config::{Agent, Config};
use crate::event::Retry;
use crate::project::ProjectName;
use crate::retry;
use crate::task::history::History;
use crate::task::{Task, TaskId};
use crate::transition::Trigger;

impl Scheduler {
    /// Runs the agent of a task that has ended again, in the worktree of the task and
    /// on top of what is there, as a new run of the task. Returns the task without
    /// waiting for the agent: Preparing if a slot is free, and Queued otherwise.
    ///
    /// The agent gets `prompt` after everything that the user asked for before
    /// ([`crate::requests`]), and without it only what they wrote when they created the
    /// task. What they wrote for an earlier run that no agent got, for example because the
    /// conversation was gone, is the default for `prompt`. With the first prompt again, it
    /// stays for a later run. An agent that cannot get a prompt when the user talks to it gets
    /// no default, and the user says it on the terminal. `agent` defaults to the agent
    /// of the last run. Both `nook.toml` files are read again when the run starts. The
    /// worktree is not prepared again, and keeps the settings that it was prepared with,
    /// unless no run has finished preparing it.
    /// A dropped task gets a new worktree from its branch.
    /// If the task was created interactive, the user talks to the agent again, and
    /// there may be no prompt. Otherwise the agent works alone, also after a
    /// conversation.
    ///
    /// A refusal changes nothing.
    ///
    /// # Errors
    ///
    /// Fails once the scheduler is closed, if there is no such project or task, if the
    /// task is not Failed, Error, or Dropped, if `prompt` is blank and the task is not
    /// interactive, if there is no prompt to use, if the task is interactive and the
    /// agent cannot run so, if its worktree was removed, is not one of the repository, or
    /// is on another branch, if the branch is gone, and as
    /// [`config::load`](crate::config::load),
    /// [`Config::agent`](crate::config::Config::agent), and the event store do.
    pub async fn retry(
        &self,
        project: ProjectName,
        id: TaskId,
        prompt: Option<String>,
        agent: Option<String>,
    ) -> Result<Task, Error> {
        self.blocking(move |this| {
            this.run_again(&project, id, |task, history, _, config| {
                let (prompt, agent) = (prompt.as_deref(), agent.as_deref());
                retry_by_the_user(task, history, config, prompt, agent, GoesOn::No)
            })
        })
        .await
    }
}

/// The run that the user asks for if they retry `task` with `prompt` and `agent`. `starts` says
/// whether that is because the conversation is gone.
pub(super) fn retry_by_the_user(
    task: &Task,
    history: &History,
    config: &Config,
    prompt: Option<&str>,
    agent: Option<&str>,
    starts: GoesOn,
) -> Result<Again, Error> {
    retry::ensure_retryable(task)?;
    let agent = config.agent(agent.or(history.agent()))?;
    let retry = start_over(task, history, agent, prompt, starts == GoesOn::Anew)?;
    Ok(Again {
        reason: "the user asked for a retry".to_owned(),
        runs: Runs::Agent(retry, (Trigger::Retry, Trigger::RetryAtLimit), starts),
    })
}

/// The run in which `agent` works on `task` in a new conversation, with `prompt`. The default for
/// that is what the user asked for last if the agent is told everything, as `tells_all` says.
fn start_over(
    task: &Task,
    history: &History,
    agent: &Agent,
    prompt: Option<&str>,
    tells_all: bool,
) -> Result<Retry, Error> {
    let talks = history.was_created_to_talk();
    let is_blank = prompt.is_some_and(|prompt| prompt.trim().is_empty());
    if is_blank && !talks {
        return Err(Error::other("the prompt is empty"));
    }
    let first = history.first_prompt();
    prompt.map_or(Ok(()), |new| history.ensure_fits(new))?;
    // With the first prompt alone, the agent would not get the others.
    let mut left = history.undelivered.prompts().iter().rev();
    let left = left.find(|left| Some(left.as_str()) != first);
    let left = left.map(String::as_str);
    let last = history.last_asked().filter(|_| tells_all);
    let default = last.or(left).or(first);
    let prompt = prompt.or(default.filter(|_| agent.takes_prompt(talks)));
    if talks {
        agent.check_interactive(prompt.is_some())?;
    } else if prompt.is_none() {
        let id = task.id;
        return Err(Error::other(format!("task {id} has no recorded prompt")));
    }
    Ok(Retry {
        prompt: prompt.map(str::to_owned),
        agent: agent.name.clone(),
        interactive: talks,
        fix: Vec::new(),
    })
}

#[cfg(test)]
mod tests {
    use tokio::runtime::Handle;

    use super::start_over;
    use crate::config::event::samples::sample_config;
    use crate::event::{Event, Retry, StateChanged};
    use crate::project::ProjectName;
    use crate::scheduler::Scheduler;
    use crate::scheduler::tests::run_again_while_the_earlier_run_ends;
    use crate::store::fixture::{Fixture, created, recorded};
    use crate::task::TaskState;
    use crate::task::history::History;
    use crate::transition::Trigger;

    #[test]
    fn a_retry_has_a_default_only_for_an_agent_that_can_get_it() {
        let step = |from, trigger| StateChanged::new(from, trigger, "test".to_owned()).unwrap();
        let mut first = created("nook/1");
        (first.prompt, first.interactive) = (Some("first".to_owned()), true);
        let resume = step(TaskState::Error, Trigger::Resume).with_retry(Retry {
            prompt: Some("left".to_owned()),
            agent: "plain".to_owned(),
            interactive: true,
            fix: Vec::new(),
        });
        let events = [
            Event::TaskCreated(first.clone()),
            Event::StateChanged(step(TaskState::Preparing, Trigger::PreparationFailed)),
            Event::StateChanged(resume),
            Event::StateChanged(step(TaskState::Preparing, Trigger::ConversationGone)),
        ];
        let task = Fixture::new().open().create_task(|_| first).unwrap();
        for (count, default) in [(2, "first"), (4, "left")] {
            let history = History::read(recorded(events[..count].to_vec()));
            for (arg, expected) in [("{prompt}", Some(default)), ("chat", None)] {
                let mut agent = sample_config().agents.remove(0);
                agent.interactive_args = Some(vec![arg.to_owned()]);
                for tells_all in [false, true] {
                    let retry = start_over(&task, &history, &agent, None, tells_all).unwrap();
                    assert_eq!(retry.prompt.as_deref(), expected, "{arg}");
                }
                let told = start_over(&task, &history, &agent, Some("a"), false);
                assert_eq!(told.is_ok(), expected.is_some(), "{arg}");
            }
        }
    }

    #[tokio::test]
    async fn a_retry_waits_for_a_run_that_has_yet_to_compare_the_refs() {
        let ask = |scheduler: &Scheduler, project: &ProjectName, id| {
            Handle::current().block_on(scheduler.retry(project.clone(), id, None, None))
        };
        run_again_while_the_earlier_run_ends(TaskState::Running, TaskState::Preparing, ask).await;
    }
}
