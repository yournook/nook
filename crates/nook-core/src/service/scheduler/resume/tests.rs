use std::fs;
use std::os::unix::fs::symlink;

use nook_protocol::event::{Event, Retry, SessionReported, StateChanged};

use super::{can_never_go_on, go_on};
use crate::records::config::load_project;
use crate::records::store::fixture::{created, recorded};
use crate::records::task::history::History;
use crate::records::task::{Task, TaskState};
use crate::records::transition::Trigger;
use crate::run::resume::{IfResumed, if_resumed};
use crate::service::scheduler::fixture::App;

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
fn only_a_conversation_that_is_gone_is_given_up_for_a_new_one() {
    let app = App::new(
        "[[agent]]\nname = \"fake\"\nkind = \"claude-code\"\ncommand = \"true\"\n\
         args = [\"{prompt}\"]\n",
    );
    let record = app.home.path().join("record.jsonl");
    let (_, loaded) = load_project(&app.nook, &app.project).unwrap();
    let mut first = created("nook/1");
    first.agent = Some("fake".to_owned());
    let step = |from, trigger| {
        Event::StateChanged(StateChanged::new(from, trigger, "test".to_owned()).unwrap())
    };
    let history = History::read(recorded(vec![
        Event::TaskCreated(first),
        Event::ConfigRecorded((&loaded).into()),
        step(TaskState::Preparing, Trigger::PreparationSucceeded),
        Event::SessionReported(SessionReported {
            session: "0a218508-f669-482b-ad25-ea58910aeb76".to_owned(),
            transcript: Some(record.clone()),
        }),
        step(TaskState::Running, Trigger::AgentFailed),
    ]));
    let mut config = loaded.config;
    let accounts = &app.scheduler.0.accounts;

    assert!(can_never_go_on(&history, accounts, &config, false));
    // A link to itself is an error for everyone, also for root.
    symlink(&record, &record).unwrap();
    assert!(!can_never_go_on(&history, accounts, &config, false));
    fs::remove_file(&record).unwrap();
    fs::write(&record, "{\"type\":\"user\"}\n").unwrap();
    assert!(!can_never_go_on(&history, accounts, &config, false));
    config.agents.clear();
    assert!(can_never_go_on(&history, accounts, &config, false));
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
