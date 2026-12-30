use nook_protocol::event::{AgentStarted, ProcessGroupStarted, StateChanged};

use crate::records::config::Failure;
use crate::records::limit_wait::LimitStep;
use crate::records::store::fixture::{Fixture, change, created};
use crate::records::task::TaskState;
use crate::records::task::event::samples::sample_limit;
use crate::records::transition::Trigger;
use crate::run::recovery::event::Leader;
use crate::system::boot::boot_id;

fn group(pgid: u32, started: Option<String>) -> ProcessGroupStarted {
    let leader = Leader {
        pgid,
        started,
        mark: None,
    };
    ProcessGroupStarted::new(leader, boot_id().unwrap())
}

/// How far a step got.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Got {
    /// Nothing was started.
    Nowhere,
    /// Its group is recorded. Its command waits for that, and may never run.
    Recorded,
    /// It is an agent, and its command runs.
    Runs,
}

#[test]
fn only_the_error_of_a_resume_without_an_agent_says_that_the_task_still_waits() {
    use Got::{Nowhere, Recorded, Runs};
    use TaskState::{Error, Passed, Preparing, Running, Verifying};
    let end = |from| change(from, Error, "it failed");
    let stopped = StateChanged::new(Preparing, Trigger::Interrupted, "stopped".to_owned());
    let (resumes, by_user) = (Trigger::ConditionMet, Trigger::Resume);
    // How the run began, how far the step of each of its states got, and its end.
    for (trigger, steps, end, waits) in [
        (resumes, vec![(Preparing, Recorded)], end(Preparing), true),
        (
            resumes,
            vec![(Preparing, Recorded), (Running, Nowhere)],
            end(Running),
            true,
        ),
        // The command of the agent is missing, or the daemon was killed before it ran.
        (
            resumes,
            vec![(Preparing, Nowhere), (Running, Recorded)],
            end(Running),
            true,
        ),
        (by_user, vec![(Preparing, Recorded)], end(Preparing), false),
        // The agent has started, whatever was started after it.
        (
            resumes,
            vec![(Preparing, Nowhere), (Running, Runs)],
            end(Running),
            false,
        ),
        (
            resumes,
            vec![(Preparing, Nowhere), (Running, Runs), (Running, Recorded)],
            end(Running),
            false,
        ),
        (
            resumes,
            vec![(Preparing, Nowhere), (Running, Runs), (Verifying, Recorded)],
            end(Verifying),
            false,
        ),
        // That it started could not be recorded, but its work is there.
        (
            resumes,
            vec![
                (Preparing, Nowhere),
                (Running, Recorded),
                (Verifying, Nowhere),
            ],
            end(Verifying),
            false,
        ),
        // Nook asked the agent to solve a conflict before the gates, and this one did not start. But
        // the one that was resumed did its work.
        (
            resumes,
            [Preparing, Running, Verifying, Running]
                .map(|state| (state, Nowhere))
                .to_vec(),
            end(Running),
            false,
        ),
        // It is no error.
        (
            resumes,
            vec![(Preparing, Nowhere), (Running, Nowhere)],
            change(Running, Passed, "nothing changed"),
            false,
        ),
        (resumes, vec![(Preparing, Nowhere)], stopped.unwrap(), false),
    ] {
        let mut store = Fixture::new().open();
        let id = store.create_task(|_| created("nook/1")).unwrap().id;
        store
            .change_state(id, change(Preparing, Running, "ready"))
            .unwrap();
        // The agent of the run before.
        store.record_process_group(id, group(1, None)).unwrap();
        let started = AgentStarted { pgid: 1 };
        store.record_agent_started(id, started.clone()).unwrap();
        let stop = end_at_limit();
        store.change_state(id, stop).unwrap();
        let begins = StateChanged::new(Error, trigger, "it is over".to_owned());
        store.change_state(id, begins.unwrap()).unwrap();
        let mut last = Preparing;
        for &(state, got) in &steps {
            if state != last {
                store
                    .change_state(id, change(last, state, "goes on"))
                    .unwrap();
                last = state;
            }
            if got != Nowhere {
                store.record_process_group(id, group(1, None)).unwrap();
            }
            if got == Runs {
                store.record_agent_started(id, started.clone()).unwrap();
            }
        }

        let found = store.end_of_start(id, end.clone(), false).unwrap();

        let expected = StateChanged {
            limit_step: waits.then_some(LimitStep::StillWaits),
            ..end.clone()
        };
        assert_eq!(found, expected, "{trigger} {steps:?}");
    }
}

fn end_at_limit() -> StateChanged {
    let stop = change(TaskState::Running, TaskState::Error, "usage limit");
    { stop.with_usage_limit(Some(sample_limit())) }.waiting_for_limit(true)
}

/// That the agent started may not have been recorded, but it can have changed a Git setting.
#[test]
fn an_agent_counts_as_started_if_its_kept_end_or_whoever_ends_the_run_says_so() {
    use TaskState::{Error, Preparing, Running, Verifying};
    let failed = || change(Running, Error, "it failed");
    let of_itself = failed().with_failure(Some(Failure::Agent));
    for (kept, has_run, waits) in [
        (None, false, true),
        (None, true, false),
        (Some(failed()), false, true),
        (Some(of_itself), false, false),
        (Some(end_at_limit()), false, false),
        (Some(change(Running, Verifying, "it is done")), false, false),
    ] {
        let mut store = Fixture::new().open();
        let id = store.create_task(|_| created("nook/1")).unwrap().id;
        let ready = change(Preparing, Running, "ready");
        store.change_state(id, ready.clone()).unwrap();
        store.change_state(id, end_at_limit()).unwrap();
        let begins = StateChanged::new(Error, Trigger::ConditionMet, "it is over".to_owned());
        store.change_state(id, begins.unwrap()).unwrap();
        store.change_state(id, ready).unwrap();
        if let Some(kept) = &kept {
            store.keep_end(id, kept);
        }

        let end = failed().with_failure(Some(Failure::Agent));
        let found = store.end_of_start(id, end, has_run).unwrap();

        let still_waits = found.limit_step == Some(LimitStep::StillWaits);
        assert_eq!(still_waits, waits, "{kept:?} {has_run}");
        // An agent that never started did nothing that a retry could do better.
        assert_eq!(found.failure.is_none(), waits, "{kept:?} {has_run}");
    }
}
