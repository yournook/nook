use nook_protocol::config::event::samples::sample_config;
use nook_protocol::event::{AgentStarted, ConfigRecorded, Retry, StateChanged};

use super::unfinished_and_retried;
use crate::records::config::{Failure, RetryRule};
use crate::records::store::EventStore;
use crate::records::store::fixture::{Fixture, created};
use crate::records::task::TaskId;
use crate::records::transition::Trigger;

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

#[test]
fn nook_goes_on_with_unfinished_work_only_if_a_rule_says_so_and_no_person_is_there() {
    for (max, on, is_retried) in [
        (1, vec![Failure::Timeout], true),
        (1, vec![Failure::Check, Failure::Agent], false),
        (0, vec![Failure::Timeout], false),
    ] {
        let fixture = Fixture::new();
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
        let goes_on = |store: &mut EventStore| unfinished_and_retried(store, id).unwrap();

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
