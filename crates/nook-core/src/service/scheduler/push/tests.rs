use nook_protocol::event::{ConfigRecorded, Event};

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
