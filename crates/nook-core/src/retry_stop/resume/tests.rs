//! What a resume of a held retry does is tested with an agent that runs, in
//! `scheduler/next_start/tests/limit/held.rs`.

use std::fs;
use std::path::Path;
use std::time::UNIX_EPOCH;

use nook_agent::Kind;
use nook_test_support::TempHome;

use super::*;
use crate::config::event::samples::sample_config;
use crate::config::{Agent, Settings};
use crate::environment::Environment;
use crate::event::{ConfigRecorded, Event, Retry, SessionReported, StateChanged};
use crate::paths::NookDir;
use crate::retry_stop::RetryStop;
use crate::status::describe;
use crate::store::fixture::{created, recorded};
use crate::task::TaskState;
use crate::task::samples::task;
use crate::transition::Trigger;

fn step(from: TaskState, trigger: Trigger) -> StateChanged {
    StateChanged::new(from, trigger, "test".to_owned()).unwrap()
}

#[test]
fn a_task_that_was_created_to_talk_works_alone_in_its_held_retry() {
    let home = TempHome::new();
    let record = home.path().join("record.jsonl");
    fs::write(&record, "{\"type\":\"user\"}\n").unwrap();
    // The user could not talk to this agent.
    let agent = Agent {
        name: "fake".to_owned(),
        kind: Some("claude-code".parse::<Kind>().unwrap()),
        interactive_args: None,
        ..sample_config().agents.remove(0)
    };
    let mut config = Config::merge(Settings::default(), Settings::default());
    config.agents = vec![agent.clone()];
    let ran_with = ConfigRecorded {
        agents: vec![agent],
        ..sample_config()
    };
    let accounts = Accounts::new(NookDir::new(home.nook_dir()), Environment::default());
    let mut first = created("nook/1");
    first.interactive = true;
    let retry = step(TaskState::Error, Trigger::AutoRetryAtLimit).resuming(true, false);
    let events = vec![
        Event::TaskCreated(first),
        Event::ConfigRecorded(ran_with),
        Event::StateChanged(step(TaskState::Preparing, Trigger::PreparationSucceeded)),
        Event::SessionReported(SessionReported {
            session: "0a218508-f669-482b-ad25-ea58910aeb76".to_owned(),
            transcript: Some(record),
        }),
        Event::StateChanged(step(TaskState::Running, Trigger::AgentFailed)),
        Event::StateChanged(retry.with_retry(Retry {
            prompt: None,
            agent: "fake".to_owned(),
            interactive: false,
            fix: Vec::new(),
        })),
    ];
    let history = History::read(recorded(events));
    assert!(history.was_created_to_talk());

    let does = if_resumed(&history, &accounts, &config).unwrap();

    assert_eq!((&*does.agent, does.talks), ("fake", false));
}

/// A task that has ended can say too that its next retry is held, and is resumed as always.
#[test]
fn only_a_task_that_waits_in_the_queue_is_told_about_the_retry_that_waits() {
    let stop = RetryStop {
        at: UNIX_EPOCH,
        task: TaskId::new(7).unwrap(),
    };
    for (state, stop, can_ask, is_held) in [
        (TaskState::Queued, Some(stop), true, true),
        (TaskState::Waiting, Some(stop), true, true),
        (TaskState::Queued, None, false, false),
        (TaskState::Error, Some(stop), true, false),
    ] {
        let mut details = describe(task(state), Path::new("/logs"), History::default());
        details.task.starts.retry_stop = stop;
        let yes = details.about_resume();
        assert_eq!(yes.as_deref(), can_ask.then_some("yes"), "{state}");
        details.cannot_resume = Some("why".to_owned());
        let no = details.about_resume();
        assert_eq!(no.as_deref(), can_ask.then_some("no, why"), "{state}");
        let refused = details.refusal_to_resume().unwrap();
        let is_told = refused.contains("the retry that waits");
        assert_eq!(is_told, is_held, "{state}: {refused}");
    }
}
