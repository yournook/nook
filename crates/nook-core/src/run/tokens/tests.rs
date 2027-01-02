//! What is recorded for whole runs is in `nook-cli/tests/tokens.rs`.

use std::path::Path;

use nook_agent::Tokens;
use nook_protocol::event::{AgentStarted, Event};

use super::{record, record_left};
use crate::records::config::event::samples::sample_config;
use crate::records::store::EventStore;
use crate::records::store::fixture::{Fixture, created};
use crate::records::task::TaskId;

fn with_agent(fixture: &Fixture) -> (EventStore, TaskId) {
    let mut store = fixture.open();
    let mut created = created("nook/1");
    created.agent = Some("plain".to_owned());
    let id = store.create_task(|_| created).unwrap().id;
    store
        .record(id, Event::ConfigRecorded(sample_config()))
        .unwrap();
    let started = Event::AgentStarted(AgentStarted { pgid: 7 });
    store.record(id, started).unwrap();
    (store, id)
}

#[tokio::test]
async fn an_agent_about_which_nothing_is_known_leaves_no_event() {
    let fixture = Fixture::new();
    let (mut store, id) = with_agent(&fixture);
    let before = store.events(id).unwrap().len();
    record(&mut store, id, Path::new("/none"), true).await;
    record_left(&mut store, id, Path::new("/none"));
    assert_eq!(store.events(id).unwrap().len(), before);
    let sum = store.task(id).unwrap().tokens.sum();
    assert_eq!(sum, Some(Tokens::UNKNOWN));
}
