//! A task that has stopped can be resumed: its agent goes on in the conversation that it had,
//! in the same worktree, as a new run of the task. It waits in Queued like a retry.

use super::Scheduler;
use super::run_again::{Again, Runs};
use crate::Error;
use crate::account::{Accounts, Obstacle};
use crate::config::Config;
use crate::event::Retry;
use crate::project::ProjectName;
use crate::resume::{IfResumed, agent_of, check, check_state, refuse};
use crate::task::history::History;
use crate::task::{Task, TaskId};
use crate::transition::Trigger;

impl Scheduler {
    /// Lets the agent of a task that has stopped go on in its last conversation, as a new run
    /// of the task. Returns the task without waiting for the agent: Preparing if a slot is
    /// free, and Queued otherwise.
    ///
    /// The agent gets `prompt`, and what happened to the task since it stopped, with everything
    /// that the user wrote since and no agent got. The last of that is the default for `prompt`,
    /// unless the agent cannot get one: then it stays for a later run. Without either, the agent
    /// is told to go on. A later retry gets the prompt too, after what the user asked for before.
    /// The user talks to the agent if the task was created interactive, whatever the last
    /// conversation was.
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
                let talks = history.was_created_to_talk();
                let accounts = &this.0.accounts;
                let retry = go_on(task, history, accounts, config, prompt.clone(), talks)??;
                let triggers = (Trigger::Resume, Trigger::ResumeAtLimit);
                Ok(Again {
                    reason: "the user resumed the task".to_owned(),
                    runs: Runs::Agent(retry, triggers, true),
                })
            })
        })
        .await
    }
}

/// The run in which the agent of `task` goes on in its last conversation, with `prompt`. `talks`
/// says whether the user talks to it. The inner error says why the agent cannot go on in it.
///
/// # Errors
///
/// Fails if nobody can say now whether it can, because of its account. The conversation is not
/// lost then.
pub(super) fn go_on(
    task: &Task,
    history: &History,
    accounts: &Accounts,
    config: &Config,
    prompt: Option<String>,
    talks: bool,
) -> Result<Result<Retry, Error>, Error> {
    // First, because the record is in the home of the account.
    let has_account = match accounts.check(history.conversation(), &config.env) {
        Err(Obstacle::Now(why)) => return Err(refuse(task, &why)),
        Err(Obstacle::Lasting(why)) => Err(why),
        Ok(()) => Ok(()),
    };
    Ok(go_on_with(
        task,
        history,
        has_account,
        config,
        prompt,
        talks,
    ))
}

/// Like [`go_on`], once it is known whether the agent `has_account`, or why not.
fn go_on_with(
    task: &Task,
    history: &History,
    has_account: Result<(), String>,
    config: &Config,
    prompt: Option<String>,
    talks: bool,
) -> Result<Retry, Error> {
    let is_blank = { prompt.as_deref() }.is_some_and(|prompt| prompt.trim().is_empty());
    if is_blank && !talks {
        return Err(Error::other("the prompt is empty"));
    }
    let conversation = history.conversation();
    let agent = agent_of(history, config)?;
    has_account
        .and_then(|()| check(conversation, agent, talks))
        .map_err(|why| refuse(task, &why))?;
    let without = IfResumed::of(history, agent, talks);
    let prompt = prompt.or(without.prompt);
    if talks {
        agent.check_interactive(prompt.is_some())?;
    }
    Ok(Retry {
        prompt,
        agent: without.agent,
        interactive: without.talks,
        fix: Vec::new(),
    })
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::go_on;
    use crate::config::load_project;
    use crate::event::{Event, Retry, SessionReported, StateChanged};
    use crate::resume::{IfResumed, if_resumed};
    use crate::scheduler::fixture::App;
    use crate::store::fixture::{created, recorded};
    use crate::task::history::History;
    use crate::task::{Task, TaskState};
    use crate::transition::Trigger;

    /// Resumes a task that was created interactive with each of `prompts`, with
    /// `interactive_args` of its agent. No agent got what the user wrote in `left`. Returns the
    /// prompt of each run, or why there is none.
    fn resume_to_talk(
        interactive_args: &str,
        left: Option<&str>,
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
        let mut events = vec![
            Event::TaskCreated(first),
            Event::ConfigRecorded((&loaded).into()),
            step(TaskState::Preparing, Trigger::PreparationSucceeded),
            Event::SessionReported(SessionReported {
                session: "0a218508-f669-482b-ad25-ea58910aeb76".to_owned(),
                transcript: Some(record),
            }),
            step(TaskState::Running, Trigger::AgentFailed),
        ];
        if let Some(left) = left {
            let resume =
                StateChanged::new(TaskState::Error, Trigger::Resume, "test".to_owned()).unwrap();
            events.push(Event::StateChanged(resume.with_retry(Retry {
                prompt: Some(left.to_owned()),
                agent: "fake".to_owned(),
                interactive: true,
                fix: Vec::new(),
            })));
            events.push(step(TaskState::Preparing, Trigger::ConversationGone));
        }
        let history = History::read(recorded(events));
        let stopped = Task {
            state: TaskState::Error,
            ..task.clone()
        };
        let accounts = &app.scheduler.0.accounts;
        prompts.map(|prompt| {
            let run = go_on(
                &task,
                &history,
                accounts,
                &loaded.config,
                prompt.map(str::to_owned),
                true,
            );
            let run = run.unwrap();
            if prompt.is_none() {
                // Before the user resumes the task, they are told the same.
                let does = run.as_ref().ok().map(|run| IfResumed {
                    agent: run.agent.clone(),
                    talks: run.interactive,
                    prompt: run.prompt.clone(),
                });
                let config = || Ok(loaded.config.clone());
                assert_eq!(if_resumed(&stopped, &history, accounts, config).ok(), does);
            }
            let run = run.map_err(|error| error.to_string())?;
            assert!(run.interactive);
            Ok(run.prompt)
        })
    }

    #[test]
    fn an_interactive_task_is_resumed_as_its_agent_can_talk() {
        let prompts = [None, Some("a")];
        let with = "interactive_args = [\"{prompt}\"]";
        let resumed = resume_to_talk(with, None, prompts);
        assert_eq!(resumed, [Ok(None), Ok(Some("a".to_owned()))]);
        let resumed = resume_to_talk(with, Some("left"), prompts);
        let expected = ["left", "a"].map(|prompt| Ok(Some(prompt.to_owned())));
        assert_eq!(resumed, expected);

        // The user says it on the terminal.
        let [without, blank] = resume_to_talk(with, None, [None, Some(" ")]);
        assert!(without.is_ok() && blank.is_ok(), "{blank:?}");

        // Nobody asked for a prompt, so what is left is no reason to refuse it.
        for left in [None, Some("left")] {
            let [silent, told] = resume_to_talk("interactive_args = []", left, prompts);
            assert_eq!(silent, Ok(None));
            let why = told.unwrap_err();
            let says = "does not get a prompt when it runs interactively";
            assert!(why.contains(says), "{why}");
        }

        for refused in resume_to_talk("", None, prompts) {
            let why = refused.unwrap_err();
            assert!(why.contains("interactive_args"), "{why}");
        }
    }
}
