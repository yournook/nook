//! A resume after a limit that ends before its agent starts: the daemon is killed or stopped during
//! the setup, the disk is full, the setup fails, or the account of the agent cannot be read.
//!
//! Nook began that run by itself, so nobody may be there to begin another one. The end of the run
//! therefore says that the task still waits. Each place that records such an end asks
//! [`EventStore::end_of_start`] for that. Whether a person stopped the task meanwhile is decided when
//! the end is recorded, as for every end after which Nook may go on by itself.
//!
//! That an agent started follows from [`AgentStarted`](crate::event::AgentStarted), and not from its
//! process group, which is recorded while its command still waits. That event can be missing, because
//! an agent goes on if it cannot be recorded. So an end that itself says that the agent ran does not
//! ask.

use tokio::runtime::Handle;

use crate::Error;
use crate::event::StateChanged;
use crate::limit_wait::LimitStep;
use crate::recovery::still_runs;
use crate::store::EventStore;
use crate::task::history::History;
use crate::task::{Task, TaskId, TaskState};

impl StateChanged {
    /// This end of a run that Nook had begun after a limit, whose agent never started.
    fn still_waiting(self) -> Self {
        Self {
            // The agent did nothing that it could do better.
            failure: None,
            limit_step: Some(LimitStep::StillWaits),
            ..self
        }
    }

    /// Whether this end, which was kept of an agent, tells that its command ran: nothing else
    /// succeeds, fails by itself, or stops at a limit.
    pub(crate) fn says_agent_ran(&self) -> bool {
        self.to == TaskState::Verifying || self.failure.is_some() || self.usage_limit.is_some()
    }
}

impl EventStore {
    /// `end` of the current run of the task `id`, after which the task waits as before if Nook had
    /// begun the run after a limit and its agent never started. Any other `end` stays as it is, also
    /// one that a person caused.
    ///
    /// # Errors
    ///
    /// Fails as [`EventStore::events`] does.
    pub(crate) fn end_of_start(
        &self,
        id: TaskId,
        end: StateChanged,
    ) -> Result<StateChanged, Error> {
        let is_resume = self.task(id)?.limit_wait.began_last();
        if !is_resume || end.to != TaskState::Error || end.interrupted {
            return Ok(end);
        }
        // There is something to check only after an agent.
        if end.from == TaskState::Verifying {
            return Ok(end);
        }
        if self.history(id)?.agent_started() {
            return Ok(end);
        }
        Ok(end.still_waiting())
    }
}

/// Makes sure that nothing of the last start of `task` still runs, if Nook tries that again. Its
/// setup can be on a disk that does not answer, so that nobody could stop it. This asks the system what
/// runs, so it has to be called where it may block.
///
/// # Errors
///
/// Fails if a process of it may still run. That can be over later.
pub(crate) fn ensure_over(task: &Task, history: &History) -> Result<(), Error> {
    let group = { history.process_group.clone() }.filter(|_| task.limit_wait.tries_again());
    let left = group.and_then(|group| Handle::current().block_on(still_runs(task, group)));
    left.map_or(Ok(()), |why| Err(Error::other(why)))
}

#[cfg(test)]
mod tests {
    use std::os::unix::process::CommandExt;
    use std::process::Command;

    use nook_test_support::{kill_process_group, run_until_stopped};
    use tokio::task::spawn_blocking;

    use super::ensure_over;
    use crate::event::{AgentStarted, Event, ProcessGroupStarted, StateChanged};
    use crate::limit_wait::LimitStep;
    use crate::limit_wait::samples::{begins_again, sample_limit_wait};
    use crate::recovery::boot_id;
    use crate::recovery::event::Leader;
    use crate::store::fixture::{Fixture, change, created, recorded};
    use crate::task::event::samples::sample_limit;
    use crate::task::history::History;
    use crate::task::{Task, TaskState};
    use crate::transition::Trigger;

    fn group(pgid: u32, started: Option<String>) -> ProcessGroupStarted {
        let leader = Leader {
            pgid,
            started,
            mark: None,
        };
        ProcessGroupStarted::new(leader, boot_id().unwrap(), None)
    }

    /// Asks as the scheduler does, where it may block.
    async fn why_not_over(task: &Task, history: History) -> Option<String> {
        let task = task.clone();
        let asked = spawn_blocking(move || ensure_over(&task, &history));
        asked.await.unwrap().err().map(|error| error.to_string())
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

            let found = store.end_of_start(id, end.clone()).unwrap();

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

    /// The ID of a process that ended long ago can be that of another one by now, so only a start
    /// that was cut short is looked at.
    #[tokio::test]
    async fn only_a_start_that_is_tried_again_waits_for_what_the_last_one_left() {
        let mut command = Command::new("sh");
        // One process, so that the group is gone once that has been waited for.
        command.args(["-c", &format!("exec {}", run_until_stopped())]);
        command.process_group(0);
        let mut child = crate::spawn::spawn_blocking(&mut command).unwrap();
        let end = change(TaskState::Preparing, TaskState::Error, "it failed");
        let end = Event::StateChanged(end.still_waiting());
        let id = child.id();
        let left = |started| {
            let started = Event::ProcessGroupStarted(group(id, started));
            let events = [Event::TaskCreated(created("nook/1")), started, end.clone()];
            History::read(recorded(events))
        };
        let as_it_is = crate::left::group::started(child.id()).await;
        assert!(as_it_is.is_some());
        // The last start of the sample got to its agent, and the one before did not.
        let agent_ran = Task {
            limit_wait: sample_limit_wait(),
            ..begins_again(Trigger::ConditionMet)
        };
        let event = recorded([end.clone()]).remove(0);
        let failed = Task::after(Some(begins_again(Trigger::ConditionMet)), &event).unwrap();

        let ran = why_not_over(&agent_ran, left(as_it_is.clone())).await;
        let proven = why_not_over(&failed, left(as_it_is.clone())).await;
        let unknown = why_not_over(&failed, left(None)).await;
        let another = why_not_over(&failed, left(Some("long ago".to_owned()))).await;
        let nothing = why_not_over(&failed, History::default()).await;

        kill_process_group(child.id());
        child.wait().unwrap();
        let says = Some(format!("its process group {} may still run", child.id()));
        assert_eq!((ran, nothing), (None, None));
        assert_eq!((&proven, &unknown), (&says, &says));
        assert_eq!(another, None, "the ID was given out again");
        let now = why_not_over(&failed, left(as_it_is)).await;
        assert_eq!(now, None, "it is over by now");
    }
}
