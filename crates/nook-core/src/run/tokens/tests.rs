//! What is recorded for whole runs is in `nook-cli/tests/tokens.rs`.

use std::future::{pending, ready};
use std::path::Path;
use std::sync::mpsc;
use std::time::Duration;
use std::{fs, io, thread};

use nook_agent::{Amount, Tokens};
use nook_protocol::event::{AgentStarted, Event, SessionReported, StateChanged, TaskCreated};

use nook_test_support::TempHome;
use tokio::time::Instant;

use super::{AFTER_STOP, Read, ToRead, WAIT, record, record_with};
use crate::records::config::event::samples::sample_config;
use crate::records::store::EventStore;
use crate::records::store::fixture::{Fixture, created};
use crate::records::task::{TaskId, TaskState};
use crate::records::transition::Trigger;
use crate::system::logging::logged;

/// Of Claude Code, which used 12 tokens.
pub(crate) const ANSWER: &str = r#"{"type":"assistant","timestamp":"9999-01-01T00:00:00Z","message":{"id":"msg_1","model":"m","stop_reason":"end_turn","usage":{"input_tokens":7,"output_tokens":5}}}"#;

/// What Claude Code adds to [`ANSWER`] when it ends. Without it, no number is exact.
pub(crate) const SUMS: &str = r#"{"type":"cost-state","totalCostUSD":0.5,"modelUsage":{"m":{"inputTokens":7,"cacheReadInputTokens":0,"cacheCreationInputTokens":0,"outputTokens":5}}}"#;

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

fn events(store: &EventStore, id: TaskId) -> usize {
    store.events(id).unwrap().len()
}

#[tokio::test]
async fn an_agent_about_which_nothing_is_known_leaves_no_event() {
    let fixture = Fixture::new();
    let mut store = fixture.open();
    let id = with_agent(&mut store, Path::new("/none"));
    let before = events(&store, id);
    record(&mut store, id, Path::new("/none"), true, pending()).await;
    assert_eq!(events(&store, id), before);
    let sum = store.task(id).unwrap().tokens.sum();
    assert_eq!(sum, Some(Tokens::UNKNOWN));
}

/// Most agents that somebody stops have told what they used by then.
#[tokio::test]
async fn an_agent_that_was_stopped_is_counted_too() {
    let (fixture, dir) = (Fixture::new(), TempHome::new());
    let file = dir.path().join("transcript.jsonl");
    fs::write(&file, format!("{ANSWER}\n{SUMS}\n")).unwrap();
    let mut store = fixture.open();
    let id = with_agent(&mut store, &file);
    record(&mut store, id, Path::new("/none"), false, ready(())).await;
    let sum = store.task(id).unwrap().tokens.sum().unwrap();
    assert_eq!(sum.total, Amount::at_least(12));
}

fn hangs(_: &ToRead, _: bool) -> io::Result<Tokens> {
    loop {
        thread::park();
    }
}

fn panics(_: &ToRead, _: bool) -> io::Result<Tokens> {
    panic!("an adapter with a mistake");
}

/// As on a disk that does not answer. The runtime ends with the daemon.
#[test]
fn a_read_that_does_not_return_holds_up_neither_the_task_nor_a_stop_nor_the_end() {
    for (read, is_stopped, takes, says) in [
        (hangs as Read, false, Some(WAIT), "takes too long"),
        (hangs, true, Some(AFTER_STOP), "somebody stopped"),
        (panics, false, None, "panicked"),
    ] {
        let (tell, told) = mpsc::channel();
        thread::spawn(move || {
            let fixture = Fixture::new();
            let mut store = fixture.open();
            let id = with_agent(&mut store, Path::new("/none"));
            let before = events(&store, id);
            let mut runtime = tokio::runtime::Builder::new_current_thread();
            runtime.enable_time().start_paused(takes.is_some());
            let runtime = runtime.build().unwrap();
            let stop = async {
                if !is_stopped {
                    pending::<()>().await;
                }
            };
            let records = async {
                let begun = Instant::now();
                record_with(read, &mut store, id, Path::new("/none"), true, stop).await;
                begun.elapsed()
            };
            let (took, log) = logged(|| runtime.block_on(records));
            drop(runtime);
            assert_eq!(events(&store, id), before);
            tell.send((took, log)).unwrap();
        });
        let ended = told.recv_timeout(Duration::from_secs(60));
        let (took, log) = ended.expect("nothing waits for the read");
        assert!(log.contains(says), "{log}");
        if let Some(takes) = takes {
            let is_right = (takes..takes + Duration::from_millis(10)).contains(&took);
            assert!(is_right, "{took:?}");
        }
    }
}

#[test]
fn what_cannot_be_read_is_unknown_and_in_the_log() {
    let (fixture, dir) = (Fixture::new(), TempHome::new());
    let file = dir.path().join("file");
    fs::write(&file, "").unwrap();
    let mut store = fixture.open();
    let id = with_agent(&mut store, &file.join("transcript"));
    let before = events(&store, id);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build();
    let records = record(&mut store, id, Path::new("/none"), true, pending());
    let ((), log) = logged(|| runtime.unwrap().block_on(records));
    assert!(log.contains("could not record the tokens"), "{log}");
    assert_eq!(events(&store, id), before);
}
