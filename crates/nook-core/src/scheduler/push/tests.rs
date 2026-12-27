use crate::config::event::samples::sample_config;
use crate::event::{ConfigRecorded, Event};
use crate::store::fixture::recorded;
use crate::task::history::History;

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
