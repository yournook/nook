//! What a recheck of a task starts from: the commit that an earlier run verified.
//!
//! A recheck runs the checks again on that commit, without the agent. Everything
//! it needs is read from the events of the task, so that a recheck never takes
//! the state of the worktree for the truth: it only finds out whether the
//! worktree still holds the commit.

use crate::Error;
use crate::config::Worktree;
use crate::decision::last_commit;
use crate::event::{DiffSummary, Event, RecordedEvent, Verdict, current_run};
use crate::judgment::EarlierCheck;
use crate::task::{Task, TaskState};

/// What was recorded about the runs of a task that has ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Recheck {
    /// The commit that the agent left in its last run.
    pub(crate) commit: String,
    /// What the task changed, as recorded after the agent ended.
    pub(crate) changes: DiffSummary,
    /// How the worktree was prepared, or `None` for a task from before the
    /// settings were recorded.
    pub(crate) worktree: Option<Worktree>,
    /// Every check that ended, with its run and the command it ran.
    pub(crate) earlier: Vec<EarlierCheck>,
    /// The run that the events end in.
    pub(crate) run: u32,
}

impl Recheck {
    /// Reads what a recheck of the task `id` starts from out of its `events`.
    ///
    /// # Errors
    ///
    /// Returns [`Error::CommitMissing`] if no commit or no summary of the
    /// changes was recorded since the agent last started, which is so if it did not
    /// end. The commit of an earlier run does not count then, because the agent may
    /// have changed the worktree since.
    pub(crate) fn read(task: &Task, events: &[RecordedEvent]) -> Result<Self, Error> {
        let missing = || Error::CommitMissing { id: task.id };
        let agent_run = &events[last_agent_run(events)..];
        let changes = agent_run
            .iter()
            .rev()
            .find_map(|recorded| match &recorded.event {
                Event::DiffSummaryRecorded(summary) => Some(summary.clone()),
                _ => None,
            });
        let (commit, changes) = last_commit(agent_run).zip(changes).ok_or_else(missing)?;
        let worktree = events
            .iter()
            .rev()
            .find_map(|recorded| match &recorded.event {
                Event::ConfigRecorded(config) => Some(config.worktree.clone()),
                _ => None,
            });
        Ok(Self {
            commit,
            changes,
            worktree,
            earlier: earlier_checks(events),
            run: current_run(events),
        })
    }
}

/// Where in `events` the agent last started, without a conversation in which nothing
/// happened. The commit of the run before it still holds after such a one.
fn last_agent_run(events: &[RecordedEvent]) -> usize {
    let (mut start, mut before) = (0, 0);
    for (at, recorded) in events.iter().enumerate() {
        if let Event::StateChanged(change) = &recorded.event {
            if change.retry.is_some() {
                (before, start) = (start, at);
            }
            if change.back_from.is_some() {
                start = before;
            }
        }
    }
    start
}

/// Every check that ended in `events`, which are those of one task, with its run
/// and the command it ran.
pub(crate) fn earlier_checks(events: &[RecordedEvent]) -> Vec<EarlierCheck> {
    let mut gates = Vec::new();
    let mut earlier = Vec::new();
    let mut run = 1;
    for recorded in events {
        match &recorded.event {
            Event::ConfigRecorded(config) => gates.clone_from(&config.gates),
            Event::StateChanged(change) if change.starts_run() => run += 1,
            Event::CheckResult(result) => earlier.push(EarlierCheck {
                run,
                command: gates
                    .iter()
                    .find(|gate| gate.name == result.name)
                    .map(|gate| gate.command.clone()),
                result: result.clone(),
            }),
            _ => {}
        }
    }
    earlier
}

/// Fails unless the checks of `task` may run again: it needs review, failed, or
/// ended in an error, and its last change of state is not a rejection by a
/// person. `events` are those of the task.
///
/// # Errors
///
/// Returns [`Error::NotRecheckable`] and [`Error::RejectedTask`].
pub(crate) fn ensure_recheckable(task: &Task, events: &[RecordedEvent]) -> Result<(), Error> {
    if !matches!(
        task.state,
        TaskState::NeedsReview | TaskState::Failed | TaskState::Error
    ) {
        return Err(Error::NotRecheckable {
            id: task.id,
            state: task.state,
        });
    }
    let last_change = events
        .iter()
        .rev()
        .find_map(|recorded| match &recorded.event {
            Event::StateChanged(change) => Some(change),
            _ => None,
        });
    let rejected = last_change
        .and_then(|change| change.decision.as_ref())
        .is_some_and(|decision| matches!(decision.verdict, Verdict::Rejected { .. }));
    if rejected {
        return Err(Error::RejectedTask { id: task.id });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroUsize;
    use std::path::PathBuf;
    use std::time::{Duration, UNIX_EPOCH};

    use super::{Recheck, ensure_recheckable};
    use crate::Error;
    use crate::config::{ConfigFile, Gate, OnFail, Worktree};
    use crate::event::{
        CheckOutcome, CheckResult, CommitRecorded, ConfigRecorded, Decider, Decision, DiffSummary,
        Event, RecordedEvent, Retry, StateChanged, TaskCreated, Verdict,
    };
    use crate::task::{Task, TaskId, TaskState};
    use crate::transition::Trigger;

    fn task(state: TaskState) -> Task {
        Task {
            id: TaskId::new(1).unwrap(),
            branch: "nook/1".to_owned(),
            worktree: PathBuf::from("/w"),
            state,
            reason: "test".to_owned(),
            created_at: UNIX_EPOCH,
            prompt: None,
            state_since: UNIX_EPOCH,
            running_check: None,
            waiting_check: None,
            previous_state: None,
            commit: None,
            pull_request: None,
            pull_request_status: None,
            pull_request_unreachable: None,
            push_failed: None,
            interactive: false,
            issue: None,
            given_title: None,
            note: None,
        }
    }

    fn events(events: Vec<Event>) -> Vec<RecordedEvent> {
        events
            .into_iter()
            .zip(1..)
            .map(|(event, seq)| RecordedEvent {
                seq,
                task: TaskId::new(1).unwrap(),
                recorded_at: UNIX_EPOCH,
                event,
            })
            .collect()
    }

    fn changed(from: TaskState, trigger: Trigger) -> Event {
        Event::StateChanged(StateChanged::new(from, trigger, "test".to_owned()).unwrap())
    }

    fn result(name: &str, outcome: CheckOutcome) -> Event {
        Event::CheckResult(CheckResult {
            name: name.to_owned(),
            on_fail: OnFail::Fail,
            outcome,
            exit_code: None,
            duration: Duration::ZERO,
            commit: "c0ffee".to_owned(),
            config_commit: "c0f1".to_owned(),
            env_hash: "e1".to_owned(),
        })
    }

    fn worktree(copy: &str) -> Worktree {
        Worktree {
            base: None,
            setup: None,
            setup_timeout: Duration::ZERO,
            copy: vec![PathBuf::from(copy)],
            shared: Vec::new(),
        }
    }

    fn config(command: &str, copy: &str) -> Event {
        Event::ConfigRecorded(ConfigRecorded {
            config_commit: "c0f1".to_owned(),
            max_parallel: NonZeroUsize::MIN,
            agents: Vec::new(),
            gates: vec![Gate {
                name: "test".to_owned(),
                command: command.to_owned(),
                timeout: Duration::ZERO,
                on_fail: OnFail::Fail,
                exclusive: false,
                file: ConfigFile::Project,
            }],
            protect: Vec::new(),
            risk: Vec::new(),
            auto_pull_request: true,
            worktree: worktree(copy),
            env: Vec::new(),
        })
    }

    fn verified() -> Vec<Event> {
        vec![
            Event::CommitRecorded(CommitRecorded {
                commit: "c0ffee".to_owned(),
                created: true,
            }),
            Event::DiffSummaryRecorded(DiffSummary {
                base_commit: "ba5e".to_owned(),
                files: Vec::new(),
            }),
        ]
    }

    #[test]
    fn each_check_has_its_run_and_the_command_of_the_settings_of_that_run() {
        let mut all = vec![config("make test", ".env")];
        all.extend(verified());
        all.extend([
            result("test", CheckOutcome::Failed),
            changed(TaskState::Verifying, Trigger::CheckFailed),
            changed(TaskState::Failed, Trigger::Recheck),
            config("make check", ".envrc"),
            result("test", CheckOutcome::Passed),
        ]);

        let recheck = Recheck::read(&task(TaskState::Verifying), &events(all)).unwrap();

        assert_eq!(recheck.commit, "c0ffee");
        assert_eq!(recheck.run, 2);
        assert_eq!(recheck.worktree, Some(worktree(".envrc")));
        let earlier: Vec<_> = recheck
            .earlier
            .iter()
            .map(|check| (check.run, check.result.outcome, check.command.as_deref()))
            .collect();
        assert_eq!(
            earlier,
            [
                (1, CheckOutcome::Failed, Some("make test")),
                (2, CheckOutcome::Passed, Some("make check")),
            ]
        );
    }

    #[test]
    fn a_task_from_before_the_settings_were_recorded_has_neither_settings_nor_commands() {
        let mut all = verified();
        all.push(result("test", CheckOutcome::Failed));

        let recheck = Recheck::read(&task(TaskState::Failed), &events(all)).unwrap();

        assert_eq!(recheck.worktree, None);
        assert_eq!(recheck.earlier[0].command, None);
    }

    #[test]
    fn a_task_needs_a_commit_and_the_changes_that_were_recorded() {
        for all in [
            Vec::new(),
            verified()[..1].to_vec(),
            verified()[1..].to_vec(),
        ] {
            let error = Recheck::read(&task(TaskState::Failed), &events(all)).unwrap_err();
            assert!(matches!(error, Error::CommitMissing { .. }), "{error:?}");
        }
    }

    #[test]
    fn a_conversation_in_which_nothing_happened_leaves_the_commit_of_the_run_before() {
        let talk = || {
            let change = StateChanged::new(TaskState::Failed, Trigger::Talk, "test".to_owned());
            Event::StateChanged(change.unwrap().with_retry(Retry {
                prompt: None,
                agent: "plain".to_owned(),
                interactive: Some(true),
                fix: Vec::new(),
            }))
        };
        let failed = changed(TaskState::Verifying, Trigger::CheckFailed);
        let Event::StateChanged(stop) = failed.clone() else {
            unreachable!("it is a change");
        };
        let back = || Event::StateChanged(StateChanged::back_to(stop.clone()));
        let mut all = verified();
        all.push(failed);
        let read = |all: &[Event]| Recheck::read(&task(TaskState::Failed), &events(all.to_vec()));

        for run in [2, 3] {
            all.push(talk());
            assert!(matches!(read(&all), Err(Error::CommitMissing { .. })));
            all.push(back());
            let recheck = read(&all).unwrap();
            assert_eq!((&*recheck.commit, recheck.run), ("c0ffee", run));
        }
    }

    #[test]
    fn only_a_task_that_ended_without_a_rejection_can_be_rechecked() {
        let created = Event::TaskCreated(
            TaskCreated::new(
                Trigger::Run,
                "nook/1".to_owned(),
                PathBuf::from("/w"),
                "run".to_owned(),
            )
            .unwrap(),
        );
        let rejection = |verdict| {
            let decision = Decision {
                by: Decider::User,
                commit: "c0ffee".to_owned(),
                verdict,
            };
            let change = StateChanged::decided(TaskState::NeedsReview, decision).unwrap();
            events(vec![created.clone(), Event::StateChanged(change)])
        };
        let rejected = Verdict::Rejected {
            reason: "no".to_owned(),
        };
        let approved = Verdict::Approved { reason: None };

        for state in TaskState::ALL {
            let allowed = matches!(
                state,
                TaskState::NeedsReview | TaskState::Failed | TaskState::Error
            );
            let result = ensure_recheckable(&task(state), &events(vec![created.clone()]));
            assert_eq!(result.is_ok(), allowed, "{state}");
        }
        let result = ensure_recheckable(&task(TaskState::Failed), &rejection(rejected));
        assert!(matches!(result, Err(Error::RejectedTask { .. })));
        let result = ensure_recheckable(&task(TaskState::Failed), &rejection(approved));
        assert!(result.is_ok());
    }
}
