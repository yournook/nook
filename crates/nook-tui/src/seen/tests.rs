use std::collections::BTreeSet;

use nook_protocol::event::{Event, ReasonsSeen, RecordedEvent};
use nook_protocol::protocol::{Request, Response};
use nook_protocol::reason::ReasonId;
use nook_protocol::task::Task;

use crate::app::{App, Update};
use crate::asker::{Ask, Want};
use crate::fixtures::*;
use crate::theme::Scheme;

const SIZE: (u16, u16) = (120, 34);

/// Which reasons of which run the daemon is told.
fn told(ask: &Ask) -> Option<(Option<u32>, Vec<ReasonId>)> {
    let Want::Daemon(_, request) = &ask.want else {
        return None;
    };
    match &**request {
        Request::SeeReasons { run, reasons, .. } => Some((*run, reasons.clone())),
        _ => None,
    }
}

/// At the file with two reasons, whose changes are not read yet.
fn opened() -> App {
    let (overview, results) = the_spec_twice(Vec::new());
    let mut app = app(Scheme::Plain, vec![overview]);
    app.shows_all = false;
    render(&mut app, SIZE.0, SIZE.1);
    app.open_details();
    app.settle_details();
    give_results(&mut app, results);
    press_keys(&mut app, "g");
    app.note_looked();
    app
}

fn look(app: &mut App) -> Vec<(Option<u32>, Vec<ReasonId>)> {
    app.settle_details();
    answer(app, &text_like_the_design);
    render(app, SIZE.0, SIZE.1);
    app.note_looked();
    app.asks.drain(..).filter_map(|ask| told(&ask)).collect()
}

fn count(app: &App) -> usize {
    let task = app.details.as_ref().unwrap().task;
    app.spaces.shown().looked(task).len()
}

#[test]
fn all_reasons_for_a_file_are_told_once_when_it_was_on_the_screen() {
    let mut app = opened();
    let task = app.details.as_ref().unwrap().task;
    let runs = app.spaces.shown().live.task(task).unwrap().runs;
    assert_eq!(
        app.asks.iter().filter_map(told).count(),
        0,
        "nothing is read"
    );

    let all = look(&mut app);
    assert_eq!(all.len(), 1, "{all:?}");
    assert_eq!((all[0].0, all[0].1.len()), (Some(runs), 2));
    assert_eq!(look(&mut app), []);
    assert_eq!(count(&app), 2);
}

#[test]
fn what_another_device_has_shown_is_seen_here_and_reads_nothing_again() {
    let mut elsewhere = opened();
    let task = elsewhere.details.as_ref().unwrap().task;
    let (_, reasons) = look(&mut elsewhere).remove(0);

    let mut app = opened();
    let revision = app.wanted().unwrap().revision;
    assert_eq!(count(&app), 0);
    let seen = RecordedEvent {
        seq: 50,
        task,
        recorded_at: std::time::UNIX_EPOCH,
        event: Event::ReasonsSeen(ReasonsSeen {
            reasons: reasons.clone(),
        }),
    };
    from_daemon(&mut app, Update::Message(Response::Event(Box::new(seen))));
    assert_eq!(app.wanted().unwrap().revision, revision);
    let looked = app.spaces.shown().looked(task);
    assert!(looked.iter().eq(&BTreeSet::from_iter(reasons)));
}

#[test]
fn a_new_run_has_nothing_that_was_seen() {
    let mut app = opened();
    look(&mut app);
    assert!(count(&app) > 0);
    let task = app.details.as_ref().unwrap().task;
    let now = app.spaces.shown().live.task(task).unwrap().clone();
    put(
        &mut app,
        Task {
            runs: now.runs + 1,
            ..now
        },
    );
    assert_eq!(count(&app), 0);
}
