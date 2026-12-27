use std::os::unix::process::CommandExt;
use std::process::Command;

use nook_test_support::{kill_process_group, run_until_stopped};

use super::ensure_over;
use crate::event::{Event, ProcessGroupStarted, StateChanged};
use crate::limit_wait::LimitStep;
use crate::limit_wait::samples::{begins_again, sample_limit_wait};
use crate::recovery::boot_id;
use crate::store::fixture::{Fixture, change, created, recorded};
use crate::task::event::samples::sample_limit;
use crate::task::history::History;
use crate::task::{Task, TaskState};
use crate::transition::Trigger;

fn group(pgid: u32) -> ProcessGroupStarted {
    ProcessGroupStarted {
        pgid,
        boot_id: boot_id().unwrap(),
        beside: None,
    }
}

#[test]
fn only_the_error_of_a_resume_without_an_agent_says_that_the_task_still_waits() {
    use TaskState::{Error, Passed, Preparing, Running, Verifying};
    let end = |from| change(from, Error, "it failed");
    // How the run began, its states, each with whether a process was started there, and its end.
    for (trigger, states, end, waits) in [
        (
            Trigger::ConditionMet,
            vec![(Preparing, true)],
            end(Preparing),
            true,
        ),
        (
            Trigger::ConditionMet,
            vec![(Preparing, true), (Running, false)],
            end(Running),
            true,
        ),
        (
            Trigger::Resume,
            vec![(Preparing, true)],
            end(Preparing),
            false,
        ),
        // The agent has started, whatever was started after it.
        (
            Trigger::ConditionMet,
            vec![(Preparing, false), (Running, true)],
            end(Running),
            false,
        ),
        (
            Trigger::ConditionMet,
            vec![(Preparing, false), (Running, true), (Verifying, true)],
            end(Verifying),
            false,
        ),
        // It is no error.
        (
            Trigger::ConditionMet,
            vec![(Preparing, false), (Running, false)],
            change(Running, Passed, "nothing changed"),
            false,
        ),
        (
            Trigger::ConditionMet,
            vec![(Preparing, false)],
            StateChanged::new(Preparing, Trigger::Interrupted, "stopped".to_owned()).unwrap(),
            false,
        ),
    ] {
        let mut store = Fixture::new().open();
        let id = store.create_task(|_| created("nook/1")).unwrap().id;
        store
            .change_state(id, change(Preparing, Running, "ready"))
            .unwrap();
        // That of the run before.
        store.record_process_group(id, group(1)).unwrap();
        let stop = end_at_limit();
        store.change_state(id, stop).unwrap();
        let begins = StateChanged::new(Error, trigger, "it is over".to_owned());
        store.change_state(id, begins.unwrap()).unwrap();
        let mut last = Preparing;
        for &(state, starts) in &states {
            if state != last {
                store
                    .change_state(id, change(last, state, "goes on"))
                    .unwrap();
                last = state;
            }
            if starts {
                store.record_process_group(id, group(1)).unwrap();
            }
        }

        let found = store.end_of_start(id, end.clone()).unwrap();

        let expected = StateChanged {
            limit_step: waits.then_some(LimitStep::StillWaits),
            ..end.clone()
        };
        assert_eq!(found, expected, "{trigger} {states:?}");
    }
}

fn end_at_limit() -> StateChanged {
    let stop = change(TaskState::Running, TaskState::Error, "usage limit");
    { stop.with_usage_limit(Some(sample_limit())) }.waiting_for_limit(true)
}

/// The ID of a process that ended long ago can be that of another one by now, so only a start
/// that was cut short is looked at.
#[test]
fn only_a_start_that_is_tried_again_waits_for_what_the_last_one_left() {
    let mut command = Command::new("sh");
    // One process, so that the group is gone once that has been waited for.
    command.args(["-c", &format!("exec {}", run_until_stopped())]);
    command.process_group(0);
    let mut child = crate::spawn::spawn_blocking(&mut command).unwrap();
    let started = Event::ProcessGroupStarted(group(child.id()));
    let left = History::read(recorded([Event::TaskCreated(created("nook/1")), started]));
    // The last start of the sample got to its agent, and the one before did not.
    let agent_ran = Task {
        limit_wait: sample_limit_wait(),
        ..begins_again(Trigger::ConditionMet)
    };
    let end = change(TaskState::Preparing, TaskState::Error, "it failed");
    let event = recorded([Event::StateChanged(end.still_waiting())]).remove(0);
    let failed = Task::after(Some(begins_again(Trigger::ConditionMet)), &event).unwrap();

    let found = [&agent_ran, &failed].map(|task| ensure_over(task, &left));
    let nothing = ensure_over(&failed, &History::default());

    kill_process_group(child.id());
    child.wait().unwrap();
    let [ran, failed_start] = found;
    assert!(ran.is_ok() && nothing.is_ok());
    let says = format!("its process group {} may still run", child.id());
    assert_eq!(failed_start.unwrap_err().to_string(), says);
    assert!(ensure_over(&failed, &left).is_ok(), "it is over by now");
}
