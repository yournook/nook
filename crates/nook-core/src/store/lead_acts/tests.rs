//! What a lead does is recorded only for the task as it has seen it, and at most twice. They protect
//! `docs/lead.md#small-things`.

use crate::cause::SmallStep;
use crate::config::event::samples::sample_config;
use crate::error::describe;
use crate::event::{Event, StateChanged};
use crate::lead::event::samples::sample_acted;
use crate::store::EventStore;
use crate::store::fixture::{Fixture, created};
use crate::task::{TaskId, TaskState};
use crate::transition::Trigger;

const RETRY: Option<SmallStep> = Some(SmallStep::Retry);

/// A task that ended in an error.
fn stopped(store: &mut EventStore) -> TaskId {
    let number = store.tasks().unwrap().len() + 1;
    let task = store.create_task(|_| created(&format!("nook/{number}")));
    let id = task.unwrap().id;
    fails(store, id);
    id
}

fn fails(store: &mut EventStore, id: TaskId) {
    let change = StateChanged::new(
        TaskState::Preparing,
        Trigger::PreparationFailed,
        "no".to_owned(),
    );
    store.change_state(id, change.unwrap()).unwrap();
}

fn last(store: &EventStore, id: TaskId) -> u64 {
    store.events(id).unwrap().last().unwrap().seq
}

/// Lets a lead that has seen the event `seen` retry the task, or leave it.
fn acts(
    store: &mut EventStore,
    id: TaskId,
    step: Option<SmallStep>,
    seen: u64,
) -> Result<(), String> {
    let acted = Event::LeadActed(Box::new(sample_acted(step, seen)));
    let done = if step.is_some() {
        let change = StateChanged::new(TaskState::Error, Trigger::Retry, "again".to_owned());
        store.change_state_after(id, vec![acted], change.unwrap())
    } else {
        store.record_checked(id, |_| Ok(Some(acted)))
    };
    done.map(drop).map_err(|error| describe(&error))
}

#[test]
fn nothing_is_recorded_if_the_task_has_moved_since_the_lead_looked() {
    let fixture = Fixture::new();
    let mut store = fixture.open();
    let id = stopped(&mut store);
    let seen = last(&store, id);
    // Another task does not matter.
    stopped(&mut store);
    // Something is recorded at the same moment, in another connection.
    let other = Event::ConfigRecorded(sample_config());
    fixture.open().record(id, other).unwrap();
    let events = store.events(id).unwrap();
    assert!(events.last().unwrap().seq > seen);

    for step in [RETRY, None] {
        let refused = acts(&mut store, id, step, seen).unwrap_err();
        assert!(
            refused.contains("something happened to task 1"),
            "{refused}"
        );
    }

    assert_eq!(store.events(id).unwrap(), events);
    let seen = last(&store, id);
    acts(&mut store, id, RETRY, seen).unwrap();
    assert_eq!(store.task(id).unwrap().state, TaskState::Preparing);
}

/// Neither a person, a retry, nor a new daemon gives a lead more.
#[test]
fn leads_act_twice_on_a_task_over_its_whole_life() {
    let fixture = Fixture::new();
    let mut store = fixture.open();
    let id = stopped(&mut store);
    for _ in 0..2 {
        // To leave it is no step.
        let seen = last(&store, id);
        acts(&mut store, id, None, seen).unwrap();
        let seen = last(&store, id);
        acts(&mut store, id, RETRY, seen).unwrap();
        fails(&mut store, id);
        // One of a person does not count.
        let change = StateChanged::new(TaskState::Error, Trigger::Retry, "again".to_owned());
        store.change_state(id, change.unwrap()).unwrap();
        fails(&mut store, id);
    }
    drop(store);
    let mut store = fixture.open();
    assert_eq!(store.history(id).unwrap().steps_of_leads, 2);

    let seen = last(&store, id);
    let refused = acts(&mut store, id, RETRY, seen).unwrap_err();
    assert_eq!(
        refused,
        "leads have acted on task 1 2 times already, so it is for the person"
    );
    assert_eq!(last(&store, id), seen);
    acts(&mut store, id, None, seen).unwrap();

    let acted = store.acts_of_leads().unwrap();
    let steps: Vec<_> = acted.iter().map(|(_, it)| it.step).collect();
    assert_eq!(steps, [None, RETRY, None, RETRY, None]);
    // The other tasks have their own.
    let other = stopped(&mut store);
    let seen = last(&store, other);
    acts(&mut store, other, RETRY, seen).unwrap();
}

#[test]
fn what_a_lead_found_out_is_there_until_the_task_goes_on() {
    let fixture = Fixture::new();
    let mut store = fixture.open();
    let id = stopped(&mut store);
    let left = |store: &EventStore| store.history(id).unwrap().left_by_lead;
    assert_eq!(left(&store), None);
    let seen = last(&store, id);
    acts(&mut store, id, None, seen).unwrap();
    assert_eq!(left(&store), Some(sample_acted(None, seen)));
    let change = StateChanged::new(TaskState::Error, Trigger::Retry, "again".to_owned());
    store.change_state(id, change.unwrap()).unwrap();
    assert_eq!(left(&store), None);
    fails(&mut store, id);
    assert_eq!(left(&store), None);
}
