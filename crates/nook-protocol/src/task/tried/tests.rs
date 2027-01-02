use super::Tried;
use crate::check::event::samples::sample_result;
use crate::config::OnFail;
use crate::event::samples::{created, recorded};
use crate::event::{CheckOutcome, CheckResult, Event, Retry, StateChanged};
use crate::fix::Fault;
use crate::task::{Task, TaskState};
use crate::transition::Trigger;

struct Told(Vec<Event>);

impl Told {
    /// Whose gate `test` failed the task.
    fn failed() -> Self {
        let mut told = Self(vec![Event::TaskCreated(created("nook/1"))]);
        told.fire(Trigger::PreparationSucceeded);
        told.checks(&["test"]);
        told
    }

    fn task(&self) -> Task {
        let events = recorded(self.0.clone());
        { events.iter() }.fold(None, Task::after).unwrap()
    }

    fn fire(&mut self, trigger: Trigger) {
        self.begin(trigger, None);
    }

    fn begin(&mut self, trigger: Trigger, retry: Option<Retry>) {
        let change = StateChanged::new(self.task().state, trigger, "test".to_owned()).unwrap();
        self.0
            .push(Event::StateChanged(StateChanged { retry, ..change }));
    }

    fn checks(&mut self, failing: &[&str]) {
        if self.task().state == TaskState::Running {
            self.fire(Trigger::AgentSucceeded);
        }
        for gate in failing {
            self.0.push(Event::CheckResult(CheckResult {
                name: (*gate).to_owned(),
                outcome: CheckOutcome::Failed,
                on_fail: OnFail::Fail,
                taken_from: None,
                ..sample_result()
            }));
        }
        self.fire(if failing.is_empty() {
            Trigger::ChecksPassed
        } else {
            Trigger::CheckFailed
        });
    }

    fn did_not_help(&self) -> Option<Tried> {
        self.task().did_not_help()
    }
}

fn retry(fix: Vec<Fault>, interactive: bool) -> Retry {
    Retry {
        prompt: None,
        agent: "claude".to_owned(),
        interactive,
        fix,
    }
}

fn fix() -> Retry {
    let name = "test".to_owned();
    retry(vec![Fault::GateNotPassed { name }], false)
}

#[test]
fn a_task_says_what_was_tried_once_the_same_gate_fails_again() {
    for (trigger, retry, tried) in [
        (Trigger::Fix, Some(fix()), Tried::Fix),
        (Trigger::Retry, Some(retry(vec![], false)), Tried::Agent),
        (Trigger::AutoRetry, None, Tried::Agent),
        (
            Trigger::Talk,
            Some(retry(vec![], true)),
            Tried::Conversation,
        ),
        (Trigger::Recheck, None, Tried::Gates),
    ] {
        let mut told = Told::failed();
        assert_eq!(told.did_not_help(), None);
        told.begin(trigger, retry);
        if told.task().state == TaskState::Preparing {
            told.fire(Trigger::PreparationSucceeded);
        }
        assert_eq!(told.did_not_help(), None, "{tried:?} goes on");
        told.checks(&["test"]);
        assert_eq!(told.did_not_help(), Some(tried));
        told.begin(Trigger::Fix, Some(fix()));
        assert_eq!(told.did_not_help(), None, "the next fix goes on");
    }
}

#[test]
fn a_fix_that_changed_nothing_is_told_from_one_that_did_not_help() {
    let mut told = Told::failed();
    for _ in 0..2 {
        told.begin(Trigger::Fix, Some(fix()));
        told.fire(Trigger::PreparationSucceeded);
        told.fire(Trigger::NothingFixed);
        assert_eq!(told.did_not_help(), Some(Tried::NothingChanged));
    }
}

#[test]
fn what_was_tried_did_help_if_another_gate_fails_or_none() {
    let mut told = Told::failed();
    told.begin(Trigger::Fix, Some(fix()));
    told.fire(Trigger::PreparationSucceeded);
    told.checks(&["lint"]);
    assert_eq!(told.did_not_help(), None);

    told.begin(Trigger::Fix, Some(fix()));
    told.fire(Trigger::PreparationSucceeded);
    told.checks(&[]);
    assert_eq!(told.task().tried, None);
}

#[test]
fn nothing_was_tried_if_the_agent_never_went_on() {
    let mut told = Told::failed();
    let stop = told.0.iter().rev().find_map(|event| match event {
        Event::StateChanged(change) => Some(change.clone()),
        _ => None,
    });
    told.begin(Trigger::Talk, Some(retry(vec![], true)));
    let back = StateChanged::back_to(stop.unwrap());
    told.0.push(Event::StateChanged(back));
    assert_eq!(told.task().state, TaskState::Failed);
    assert_eq!(told.task().tried, None);
}
