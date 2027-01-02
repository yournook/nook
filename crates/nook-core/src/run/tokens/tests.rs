//! What is recorded for whole runs is in `nook-cli/tests/tokens.rs`.

use std::cell::Cell;
use std::fs;
use std::path::Path;

use nook_agent::Tokens;
use nook_protocol::event::{AgentStarted, Event, SessionReported, StateChanged, TaskCreated};

use nook_test_support::TempHome;

use super::{TIME, record, record_left};
use crate::records::config::event::samples::sample_config;
use crate::records::store::EventStore;
use crate::records::store::fixture::{Fixture, created};
use crate::records::task::{TaskId, TaskState};
use crate::records::transition::Trigger;
use crate::system::logging::logged;

/// Of Claude Code, which used 12 tokens.
pub(crate) const ANSWER: &str = r#"{"type":"assistant","timestamp":"9999-01-01T00:00:00Z","message":{"id":"msg_1","model":"m","stop_reason":"end_turn","usage":{"input_tokens":7,"output_tokens":5}}}"#;

/// A Running task, whose agent is Claude Code and named this `transcript`.
pub(crate) fn with_agent(store: &mut EventStore, transcript: &Path) -> TaskId {
    let created = |id| TaskCreated {
        agent: Some("plain".to_owned()),
        ..created(&format!("nook/{id}"))
    };
    let id = store.create_task(created).unwrap().id;
    store
        .record(id, Event::ConfigRecorded(sample_config()))
        .unwrap();
    let begins = StateChanged::new(
        TaskState::Preparing,
        Trigger::PreparationSucceeded,
        "ready".to_owned(),
    );
    store.change_state(id, begins.unwrap()).unwrap();
    let started = Event::AgentStarted(AgentStarted { pgid: 7 });
    store.record(id, started).unwrap();
    let reported = SessionReported {
        session: "7f0c".to_owned(),
        transcript: Some(transcript.to_owned()),
    };
    store.record(id, Event::SessionReported(reported)).unwrap();
    id
}

#[tokio::test]
async fn an_agent_about_which_nothing_is_known_leaves_no_event() {
    let fixture = Fixture::new();
    let mut store = fixture.open();
    let id = with_agent(&mut store, Path::new("/none"));
    let before = store.events(id).unwrap().len();
    record(&mut store, id, Path::new("/none"), true).await;
    record_left(&mut store, id, Path::new("/none"), &Cell::new(TIME));
    assert_eq!(store.events(id).unwrap().len(), before);
    let sum = store.task(id).unwrap().tokens.sum();
    assert_eq!(sum, Some(Tokens::UNKNOWN));
}

#[test]
fn what_cannot_be_read_is_unknown_and_in_the_log() {
    let (fixture, dir) = (Fixture::new(), TempHome::new());
    let file = dir.path().join("file");
    fs::write(&file, "").unwrap();
    let mut store = fixture.open();
    let id = with_agent(&mut store, &file.join("transcript"));
    let before = store.events(id).unwrap().len();
    let time = Cell::new(TIME);
    let ((), log) = logged(|| record_left(&mut store, id, Path::new("/none"), &time));
    assert!(log.contains("could not record the tokens"), "{log}");
    assert_eq!(store.events(id).unwrap().len(), before);
}
