use nook_protocol::event::{Event, Rescheduled, Retry, StateChanged, TaskCreated};

use crate::records::queue::Priority;
use crate::records::store::fixture::{created, recorded};
use crate::records::task::history::History;
use crate::records::task::{Task, TaskState};
use crate::records::transition::Trigger;

#[test]
fn the_agent_of_a_task_is_that_of_its_last_run_that_has_one() {
    let step = |from, trigger| StateChanged::new(from, trigger, "why".to_owned()).unwrap();
    let named = |agent: Option<&str>| {
        Event::Rescheduled(Rescheduled {
            priority: Priority::Normal,
            after: Vec::new(),
            sets_priority: false,
            agent: agent.map(str::to_owned),
        })
    };
    let retry = step(TaskState::Error, Trigger::Retry).with_retry(Retry {
        prompt: None,
        agent: "third".to_owned(),
        interactive: false,
        fix: Vec::new(),
    });
    let fails = || Event::StateChanged(step(TaskState::Preparing, Trigger::PreparationFailed));
    let new = TaskCreated {
        agent: Some("first".to_owned()),
        ..created("nook/1")
    };
    let events = [
        (Event::TaskCreated(new), "first"),
        (named(None), "first"),
        (named(Some("second")), "second"),
        (fails(), "second"),
        (Event::StateChanged(retry), "third"),
        (fails(), "third"),
        // The checks alone have no agent.
        (
            Event::StateChanged(step(TaskState::Error, Trigger::Recheck)),
            "third",
        ),
    ];
    let mut task = None;
    let mut so_far = Vec::new();
    for (event, agent) in events {
        so_far.push(event);
        let recorded = recorded(so_far.clone());
        task = Task::after(task, recorded.last().unwrap());
        assert_eq!(task.as_ref().unwrap().agent.as_deref(), Some(agent));
        // The history says the same.
        assert_eq!(History::read(recorded).agent(), Some(agent));
    }
}
