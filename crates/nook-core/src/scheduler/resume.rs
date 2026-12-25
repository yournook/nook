//! A task that has stopped can be resumed: its agent goes on in the conversation that it had,
//! in the same worktree, as a new run of the task. It waits in Queued like a retry.

use super::Scheduler;
use super::run_again::{Again, Runs};
use crate::Error;
use crate::config::Config;
use crate::event::Retry;
use crate::project::ProjectName;
use crate::resume::{check, check_state, refuse};
use crate::task::history::History;
use crate::task::{Task, TaskId};
use crate::transition::Trigger;

impl Scheduler {
    /// Lets the agent of a task that has stopped go on in its last conversation, as a new run
    /// of the task. Returns the task without waiting for the agent: Preparing if a slot is
    /// free, and Queued otherwise.
    ///
    /// The agent gets `prompt`, and what happened to the task since it stopped, with everything
    /// that the user wrote since and no agent got. The last of that is the default for `prompt`.
    /// Without either, the agent is told to go on. A later retry gets the prompt too, after what
    /// the user asked for before. The user talks to the agent if the task was created interactive,
    /// whatever the last conversation was.
    ///
    /// If the conversation is gone when the agent starts, the task is Failed, and the user is
    /// asked whether to retry it. Otherwise it is as for [`Scheduler::retry`].
    ///
    /// A refusal changes nothing.
    ///
    /// # Errors
    ///
    /// Fails if the task has not stopped or is closed, if its agent cannot go on in its last
    /// conversation, and as [`Scheduler::retry`] does.
    pub async fn resume(
        &self,
        project: ProjectName,
        id: TaskId,
        prompt: Option<String>,
    ) -> Result<Task, Error> {
        self.blocking(move |this| {
            this.run_again(&project, id, |task, history, _, config| {
                check_state(task.state).map_err(|why| refuse(task, &why))?;
                let retry = go_on(task, history, config, prompt.clone())?;
                Ok(Again {
                    reason: "the user resumed the task".to_owned(),
                    runs: Runs::Agent(retry, (Trigger::Resume, Trigger::ResumeAtLimit)),
                })
            })
        })
        .await
    }
}

/// The run in which the agent of `task` goes on in its last conversation, with `prompt`.
fn go_on(
    task: &Task,
    history: &History,
    config: &Config,
    prompt: Option<String>,
) -> Result<Retry, Error> {
    let talks = history.was_created_to_talk();
    let is_blank = { prompt.as_deref() }.is_some_and(|prompt| prompt.trim().is_empty());
    if is_blank && !talks {
        return Err(Error::other("the prompt is empty"));
    }
    let prompt = prompt.or_else(|| history.undelivered.last().map(str::to_owned));
    let conversation = history.conversation();
    let name = conversation.map(|it| it.agent.as_str());
    let agent = config.agent(name.or(history.agent()))?;
    check(conversation, agent, talks).map_err(|why| refuse(task, &why))?;
    if talks {
        agent.check_interactive(prompt.is_some())?;
    }
    Ok(Retry {
        prompt,
        agent: agent.name.clone(),
        interactive: talks,
        fix: Vec::new(),
    })
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::go_on;
    use crate::config::load_project;
    use crate::event::{Event, SessionReported, StateChanged};
    use crate::scheduler::fixture::App;
    use crate::store::fixture::{created, recorded};
    use crate::task::TaskState;
    use crate::task::history::History;
    use crate::transition::Trigger;

    /// Resumes a task that was created interactive with each of `prompts`, with
    /// `interactive_args` of its agent. Returns the prompt of each run, or why there is none.
    fn resume_to_talk(
        interactive_args: &str,
        prompts: [Option<&str>; 2],
    ) -> [Result<Option<String>, String>; 2] {
        let app = App::new(&format!(
            "[[agent]]\nname = \"fake\"\nkind = \"claude-code\"\ncommand = \"true\"\n\
             args = [\"{{prompt}}\"]\n{interactive_args}\n"
        ));
        let record = app.home.path().join("record.jsonl");
        fs::write(&record, "{\"type\":\"user\"}\n").unwrap();
        let (_, loaded) = load_project(&app.nook, &app.project).unwrap();
        let mut first = created("nook/1");
        (first.agent, first.interactive) = (Some("fake".to_owned()), true);
        let task = app.open_store().create_task(|_| first.clone()).unwrap();
        let step = |from, trigger| {
            Event::StateChanged(StateChanged::new(from, trigger, "test".to_owned()).unwrap())
        };
        let history = History::read(recorded([
            Event::TaskCreated(first),
            Event::ConfigRecorded((&loaded).into()),
            step(TaskState::Preparing, Trigger::PreparationSucceeded),
            Event::SessionReported(SessionReported {
                session: "0a218508-f669-482b-ad25-ea58910aeb76".to_owned(),
                transcript: Some(record),
            }),
            step(TaskState::Running, Trigger::AgentFailed),
        ]));
        prompts.map(|prompt| {
            let run = go_on(&task, &history, &loaded.config, prompt.map(str::to_owned));
            let run = run.map_err(|error| error.to_string())?;
            assert!(run.interactive);
            Ok(run.prompt)
        })
    }

    #[test]
    fn an_interactive_task_is_resumed_as_its_agent_can_talk() {
        let prompts = [None, Some("a")];
        let with = "interactive_args = [\"{prompt}\"]";
        let resumed = resume_to_talk(with, prompts);
        assert_eq!(resumed, [Ok(None), Ok(Some("a".to_owned()))]);

        // The user says it on the terminal.
        let [without, blank] = resume_to_talk(with, [None, Some(" ")]);
        assert!(without.is_ok() && blank.is_ok(), "{blank:?}");

        let [silent, told] = resume_to_talk("interactive_args = []", prompts);
        assert_eq!(silent, Ok(None));
        let why = told.unwrap_err();
        let says = "does not get a prompt when it runs interactively";
        assert!(why.contains(says), "{why}");

        for refused in resume_to_talk("", prompts) {
            let why = refused.unwrap_err();
            assert!(why.contains("interactive_args"), "{why}");
        }
    }
}
