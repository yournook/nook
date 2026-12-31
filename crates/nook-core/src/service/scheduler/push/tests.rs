use std::time::{Duration, UNIX_EPOCH};

use nook_protocol::event::{ConfigRecorded, Event, PushFailed};

use super::is_due;
use crate::records::config::event::samples::sample_config;
use crate::records::store::fixture::recorded;
use crate::records::task::history::History;
use crate::service::scheduler::fixture::{App, DO_NOTHING, leaves_alone};

#[test]
fn nothing_is_pushed_for_a_project_whose_disk_is_away() {
    let app = App::new(DO_NOTHING);
    drop(app.open_store());
    leaves_alone(&app.nook, &app.project, || {
        assert_eq!(app.scheduler.tasks_to_push(), Vec::new());
    });
}

#[test]
fn a_task_is_pushed_if_the_settings_of_its_last_run_say_so() {
    let ran_with_auto = |runs: &[bool]| {
        let events = runs.iter().map(|&auto_pull_request| {
            Event::ConfigRecorded(ConfigRecorded {
                auto_pull_request,
                ..sample_config()
            })
        });
        History::read(recorded(events)).ran_with_auto()
    };

    assert!(!ran_with_auto(&[]));
    assert!(!ran_with_auto(&[false]));
    assert!(ran_with_auto(&[false, true]));
    assert!(!ran_with_auto(&[true, false]));
}

/// The events of `recorded` are all of one time, which the last one is of here.
#[test]
fn pushes_without_a_connection_get_rarer() {
    let failed = || {
        Event::PushFailed(PushFailed {
            commit: "c0de".to_owned(),
            detail: "Connection refused".to_owned(),
            in_update: false,
            tries_again: true,
        })
    };
    let minute = Duration::from_mins(1);
    for (failures, minutes) in [(1, 0), (2, 1), (3, 3), (4, 7), (6, 31), (7, 60), (100, 60)] {
        let mut events = recorded((0..failures).map(|_| failed()));
        events.last_mut().unwrap().recorded_at = UNIX_EPOCH;
        let due = UNIX_EPOCH + minute * minutes;
        assert!(is_due(&events, due), "{failures}");
        let early = is_due(&events, due - Duration::from_millis(1));
        assert!(!early || minutes == 0, "{failures}");
    }
}
