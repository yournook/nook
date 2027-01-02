use nook_protocol::config::event::samples::sample_config;
use nook_protocol::event::{
    AgentNote, AgentStarted, CheckResult, ConfigRecorded, Event, Retry, StateChanged,
};
use nook_protocol::pull_request::event::samples::sample_status;
use nook_protocol::pull_request::{PullRequestState, PullRequestStatus};

use super::unfinished_and_retried;
use crate::records::config::{Failure, OnFail, RetryRule};
use crate::records::store::EventStore;
use crate::records::store::fixture::{Fixture, created};
use crate::records::task::TaskId;
use crate::records::transition::Trigger;
use crate::run::check::event::samples::sample_result;
use crate::run::judgment::EndedCheck;

fn fire(store: &mut EventStore, id: TaskId, triggers: &[Trigger]) {
    for &trigger in triggers {
        let state = store.task(id).unwrap().state;
        let mut change = StateChanged::new(state, trigger, "test".to_owned()).unwrap();
        change.retry = (trigger == Trigger::Talk).then(|| Retry {
            prompt: None,
            agent: "plain".to_owned(),
            interactive: true,
            fix: Vec::new(),
        });
        store.change_state(id, change).unwrap();
    }
}

fn runs_until_told(store: &mut EventStore, id: TaskId) {
    store
        .record_agent_started(id, AgentStarted { pgid: 7 })
        .unwrap();
    store.record_end_announced(id).unwrap();
    fire(store, id, &[Trigger::AgentSucceeded]);
}

fn begun(fixture: &Fixture, max: u32, on: Vec<Failure>) -> (EventStore, TaskId) {
    let mut store = fixture.open();
    let id = store.create_task(|_| created("nook/1")).unwrap().id;
    let retry = RetryRule {
        max,
        on,
        ..RetryRule::default()
    };
    let config = ConfigRecorded {
        retry,
        ..sample_config()
    };
    store.record_config(id, config).unwrap();
    (store, id)
}

fn ended(on_fail: OnFail, failure: Option<&str>) -> EndedCheck {
    EndedCheck {
        result: CheckResult {
            on_fail,
            ..sample_result()
        },
        failure: failure.map(str::to_owned),
    }
}

#[test]
fn nook_goes_on_with_unfinished_work_only_if_a_rule_says_so_and_no_person_is_there() {
    for (max, on, is_retried) in [
        (1, vec![Failure::Timeout], true),
        (1, vec![Failure::Check, Failure::Agent], false),
        (0, vec![Failure::Timeout], false),
    ] {
        let fixture = Fixture::new();
        let (mut store, id) = begun(&fixture, max, on);
        let goes_on = |store: &mut EventStore| unfinished_and_retried(store, id, &[]).unwrap();

        fire(&mut store, id, &[Trigger::PreparationSucceeded]);
        runs_until_told(&mut store, id);
        assert_eq!(goes_on(&mut store), is_retried.then_some(1));

        fire(&mut store, id, &[Trigger::SignalsFound, Trigger::Recheck]);
        assert_eq!(goes_on(&mut store), None, "a person had them checked again");

        fire(&mut store, id, &[Trigger::SignalsFound, Trigger::Talk]);
        runs_until_told(&mut store, id);
        assert_eq!(goes_on(&mut store), None, "a person talked to the agent");
    }
}

/// Protects `docs/resume.md#automatic-retries`, "The task needs review."
#[test]
fn nook_does_not_go_on_with_unfinished_work_if_something_waits_for_a_person() {
    let fixture = Fixture::new();
    let (mut store, id) = begun(&fixture, 1, vec![Failure::Timeout]);
    fire(&mut store, id, &[Trigger::PreparationSucceeded]);
    runs_until_told(&mut store, id);
    for (on_fail, failure, goes_on) in [
        (OnFail::Fail, None, true),
        (OnFail::Review, None, true),
        (OnFail::Review, Some("exited with code 1"), false),
    ] {
        let checks = [ended(OnFail::Fail, None), ended(on_fail, failure)];
        let unfinished = unfinished_and_retried(&mut store, id, &checks).unwrap();
        assert_eq!(unfinished.is_some(), goes_on, "{on_fail:?} {failure:?}");
    }

    let note = AgentNote {
        text: "Which database?".to_owned(),
        is_cut: false,
        is_complete: true,
    };
    store.record_note(id, note).unwrap();
    let unfinished = unfinished_and_retried(&mut store, id, &[]).unwrap();
    assert_eq!(unfinished, None, "nobody has read the note");
}

/// It would be an Error that nothing retries.
#[test]
fn nook_does_not_go_on_with_unfinished_work_once_the_pull_request_was_closed() {
    let fixture = Fixture::new();
    let (mut store, id) = begun(&fixture, 1, vec![Failure::Timeout]);
    fire(&mut store, id, &[Trigger::PreparationSucceeded]);
    runs_until_told(&mut store, id);
    for (state, goes_on) in [
        (PullRequestState::Open, true),
        (PullRequestState::Closed, false),
    ] {
        let status = PullRequestStatus {
            state,
            ..sample_status()
        };
        let observed = Event::PullRequestObserved(Box::new(status));
        store.record(id, observed).unwrap();
        let unfinished = unfinished_and_retried(&mut store, id, &[]).unwrap();
        assert_eq!(unfinished.is_some(), goes_on, "{state:?}");
    }
}
