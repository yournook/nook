//! What a recheck of a task starts from: the commit that an earlier run verified.
//!
//! A recheck runs the checks again on that commit, without the agent. Everything
//! it needs is in the [`History`] of the task, so that a recheck never takes
//! the state of the worktree for the truth: it only finds out whether the
//! worktree still holds the commit.
//!
//! A recheck can give the gates that did not finish more time. Only they run again
//! then, because the others have a result for the commit. The new limits apply to the
//! later runs of the task too, and never to another task.

pub(crate) mod protocol;

use crate::Error;
use crate::event::{CheckOutcome, DiffSummary, Verdict};
use crate::limit::GateLimit;
use crate::task::history::History;
use crate::task::{Task, TaskId, TaskState};

/// The commit that a recheck of the task `id` with this `history` runs the checks on, and
/// what the task changed.
///
/// # Errors
///
/// Fails if no commit or no summary of the changes was recorded since the agent last
/// started, which is so if it did not end. The commit of an earlier run does not
/// count then, because the agent may have changed the worktree since.
pub(crate) fn verified(id: TaskId, history: &History) -> Result<(&str, &DiffSummary), Error> {
    let found = &history.found;
    { found.commit.as_deref() }
        .zip(found.diff.as_ref())
        .ok_or_else(|| Error::other(format!("task {id} has no recorded commit")))
}

/// Fails unless each of `more_time` is a gate that did not finish in the last run of the
/// `task` with this `history`, and gets a limit that a `nook.toml` could have.
/// It names each gate once.
///
/// # Errors
///
/// Fails if one of them is not such a gate or limit, and says why.
pub(crate) fn ensure_more_time_fits(
    task: &Task,
    history: &History,
    more_time: &[GateLimit],
) -> Result<(), Error> {
    let last_result = |name: &str| {
        let mut of_the_run =
            { history.checks.iter() }.filter(|check| check.run == history.found.run);
        of_the_run.rfind(|check| check.result.name == name)
    };
    for (index, limit) in more_time.iter().enumerate() {
        let refuse = |why: String| {
            Error::other(format!(
                "the gate {:?} of task {} gets no more time: {why}",
                limit.name, task.id
            ))
        };
        if more_time[..index]
            .iter()
            .any(|other| other.name == limit.name)
        {
            return Err(refuse("it is named twice".to_owned()));
        }
        if limit.timeout.is_zero() || limit.timeout > crate::limit::MAX {
            return Err(refuse("its limit has to be from 1s to 168h".to_owned()));
        }
        let timed_out = last_result(&limit.name)
            .is_some_and(|check| check.result.outcome == CheckOutcome::TimedOut);
        if !timed_out {
            return Err(refuse(
                "it did not run out of time in the last run".to_owned(),
            ));
        }
    }
    Ok(())
}

/// Fails unless the checks of `task` may run again: it needs review, failed, or
/// ended in an error, and its last change of state is not a rejection by a
/// person.
///
/// # Errors
///
/// Fails if the task is in another state, or a person rejected it.
pub(crate) fn ensure_recheckable(task: &Task, history: &History) -> Result<(), Error> {
    if !matches!(
        task.state,
        TaskState::NeedsReview | TaskState::Failed | TaskState::Error
    ) {
        return Err(Error::other(format!(
            "task {} is {}; only a task that needs review, failed, or ended in an error can be \
             rechecked",
            task.id, task.state
        )));
    }
    let decision = { history.stopped.as_ref() }.and_then(|stop| stop.decision.as_ref());
    let rejected =
        decision.is_some_and(|decision| matches!(decision.verdict, Verdict::Rejected { .. }));
    if rejected {
        return Err(Error::other(format!(
            "task {} was rejected by the user, so it is not rechecked",
            task.id
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroUsize;
    use std::path::{Path, PathBuf};
    use std::time::{Duration, UNIX_EPOCH};

    use super::{ensure_more_time_fits, ensure_recheckable, verified};
    use crate::config::{ConfigFile, Gate, OnFail, Worktree};
    use crate::event::{
        CheckOutcome, CheckResult, CommitRecorded, ConfigRecorded, Decider, Decision, DiffSummary,
        Event, RecordedEvent, Retry, StateChanged, TaskCreated, Verdict,
    };
    use crate::limit::GateLimit;
    use crate::status;
    use crate::task::history::History;
    use crate::task::{Task, TaskId, TaskState};
    use crate::transition::Trigger;

    const NO_COMMIT: &str = "task 1 has no recorded commit";

    fn task(state: TaskState) -> Task {
        Task {
            id: TaskId::new(1).unwrap(),
            branch: "nook/1".to_owned(),
            worktree: PathBuf::from("/w"),
            state,
            reason: "test".to_owned(),
            state_event: 1,
            runs: 1,
            checks_passed: None,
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
            activity: None,
        }
    }

    fn history(events: Vec<Event>) -> History {
        let recorded = events
            .into_iter()
            .zip(1..)
            .map(|(event, seq)| RecordedEvent {
                seq,
                task: TaskId::new(1).unwrap(),
                recorded_at: UNIX_EPOCH,
                event,
            });
        History::read(recorded.collect())
    }

    /// The commit that a recheck after these events is of.
    fn commit(events: &[Event]) -> Result<String, String> {
        let history = history(events.to_vec());
        let found = verified(TaskId::new(1).unwrap(), &history);
        found
            .map(|(commit, _)| commit.to_owned())
            .map_err(|error| error.to_string())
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
            timeout: None,
            taken_from: None,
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

    fn ended() -> Vec<Event> {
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
        all.extend(ended());
        all.extend([
            result("test", CheckOutcome::Failed),
            changed(TaskState::Verifying, Trigger::CheckFailed),
            changed(TaskState::Failed, Trigger::Recheck),
            config("make check", ".envrc"),
            result("test", CheckOutcome::Passed),
        ]);

        assert_eq!(commit(&all), Ok("c0ffee".to_owned()));
        let history = history(all);
        assert_eq!(history.worktree(), Some(&worktree(".envrc")));
        let earlier: Vec<_> = { history.checks.iter() }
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

    fn more_time(from: TaskState, limits: &[(&str, u64)]) -> Event {
        let limits = limits.iter().map(|(name, secs)| GateLimit {
            name: (*name).to_owned(),
            timeout: Duration::from_secs(*secs),
        });
        let change = StateChanged::new(from, Trigger::Recheck, "test".to_owned()).unwrap();
        Event::StateChanged(change.with_more_time(limits.collect()))
    }

    #[test]
    fn each_gate_keeps_the_last_limit_that_the_user_gave_it() {
        let given = history(vec![
            more_time(TaskState::NeedsReview, &[("mutants", 5400), ("e2e", 600)]),
            changed(TaskState::Verifying, Trigger::SignalsFound),
            more_time(TaskState::NeedsReview, &[("mutants", 10_800)]),
        ]);

        let limits: Vec<_> = { given.limits.into_iter() }
            .map(|limit| (limit.name, limit.timeout.as_secs()))
            .collect();

        assert_eq!(
            limits,
            [("e2e".to_owned(), 600), ("mutants".to_owned(), 10_800)]
        );
    }

    #[test]
    fn a_recheck_with_more_time_goes_on_from_the_run_before() {
        let mut all = ended();
        all.extend([
            result("test", CheckOutcome::TimedOut),
            changed(TaskState::Verifying, Trigger::CheckFailed),
            changed(TaskState::Failed, Trigger::Recheck),
        ]);
        assert_eq!(history(all.clone()).goes_on_from, None);

        all.extend([
            changed(TaskState::Verifying, Trigger::CheckFailed),
            more_time(TaskState::Failed, &[("test", 120)]),
        ]);
        assert_eq!(history(all).goes_on_from, Some(2));
    }

    #[test]
    fn more_time_is_only_for_a_gate_that_ran_out_of_time_in_the_last_run() {
        let mut all = vec![config("make test", ".env")];
        all.extend(ended());
        all.extend([
            result("lint", CheckOutcome::TimedOut),
            changed(TaskState::Verifying, Trigger::CheckFailed),
            changed(TaskState::Failed, Trigger::Recheck),
            result("lint", CheckOutcome::Passed),
            result("test", CheckOutcome::TimedOut),
            changed(TaskState::Verifying, Trigger::CheckFailed),
        ]);
        let all = history(all);
        let task = task(TaskState::Failed);
        let limit = |name: &str, secs: u64| GateLimit {
            name: name.to_owned(),
            timeout: Duration::from_secs(secs),
        };
        let why = |limits: &[GateLimit]| {
            let error = ensure_more_time_fits(&task, &all, limits).err()?;
            Some(error.to_string())
        };
        let refused = |gate: &str, why: &str| {
            Some(format!(
                "the gate {gate:?} of task {} gets no more time: {why}",
                task.id
            ))
        };

        assert_eq!(why(&[]), None);
        assert_eq!(why(&[limit("test", 1)]), None);
        assert_eq!(why(&[limit("test", 604_800)]), None);
        let out_of_range = refused("test", "its limit has to be from 1s to 168h");
        assert_eq!(why(&[limit("test", 0)]), out_of_range);
        assert_eq!(why(&[limit("test", 604_801)]), out_of_range);
        assert_eq!(
            why(&[limit("test", 60), limit("test", 120)]),
            refused("test", "it is named twice")
        );
        // It ran out of time in run 1, but passed in the last run.
        let finished = "it did not run out of time in the last run";
        assert_eq!(why(&[limit("lint", 60)]), refused("lint", finished));
        assert_eq!(why(&[limit("e2e", 60)]), refused("e2e", finished));
    }

    #[test]
    fn a_task_from_before_the_settings_were_recorded_has_neither_settings_nor_commands() {
        let mut all = ended();
        all.push(result("test", CheckOutcome::Failed));

        let history = history(all);
        assert_eq!(history.worktree(), None);
        assert_eq!(history.checks[0].command, None);
    }

    #[test]
    fn a_task_needs_a_commit_and_the_changes_that_were_recorded() {
        for all in [Vec::new(), ended()[..1].to_vec(), ended()[1..].to_vec()] {
            assert_eq!(commit(&all), Err(NO_COMMIT.to_owned()));
        }
    }

    /// The start of a conversation about a task that failed.
    fn talk() -> Event {
        let change = StateChanged::new(TaskState::Failed, Trigger::Talk, "test".to_owned());
        Event::StateChanged(change.unwrap().with_retry(Retry {
            prompt: None,
            agent: "plain".to_owned(),
            interactive: Some(true),
            fix: Vec::new(),
        }))
    }

    #[test]
    fn after_conversations_in_which_nothing_happened_a_check_can_still_go_on() {
        let failed = changed(TaskState::Verifying, Trigger::CheckFailed);
        let Event::StateChanged(stop) = failed.clone() else {
            unreachable!("it is a change");
        };
        let mut all = vec![config("make test", ".env")];
        all.extend(ended());
        all.extend([result("test", CheckOutcome::TimedOut), failed]);
        let task = task(TaskState::Failed);
        let limit = GateLimit {
            name: "test".to_owned(),
            timeout: Duration::from_mins(2),
        };
        for _ in 0..2 {
            all.push(talk());
            let fits =
                ensure_more_time_fits(&task, &history(all.clone()), std::slice::from_ref(&limit));
            assert_eq!(
                fits.unwrap_err().to_string(),
                format!(
                    "the gate \"test\" of task {} gets no more time: it did not run out of time \
                     in the last run",
                    task.id
                ),
                "it goes on"
            );
            all.push(Event::StateChanged(StateChanged::back_to(stop.clone())));
            let before = history(all.clone());
            ensure_more_time_fits(&task, &before, std::slice::from_ref(&limit)).unwrap();

            let mut goes_on = all.clone();
            goes_on.push(more_time(TaskState::Failed, &[("test", 120)]));
            assert_eq!(history(goes_on).goes_on_from, Some(1));
        }
    }

    #[test]
    fn after_a_fix_that_changed_nothing_a_check_can_go_on_as_the_details_offer_it() {
        let mut all = vec![config("make test", ".env")];
        all.extend(ended());
        let Event::CheckResult(mut timed_out) = result("test", CheckOutcome::TimedOut) else {
            unreachable!("it is a result");
        };
        timed_out.timeout = Some(Duration::from_mins(1));
        all.push(Event::CheckResult(timed_out));
        all.push(changed(TaskState::Verifying, Trigger::CheckFailed));
        all.push(talk());
        all.push(changed(TaskState::Preparing, Trigger::PreparationSucceeded));
        all.push(changed(TaskState::Running, Trigger::NothingFixed));
        let task = task(TaskState::Failed);

        let offered = status::describe(task.clone(), Path::new("/nowhere"), history(all.clone()))
            .did_not_finish();

        assert_eq!(offered.len(), 1);
        ensure_more_time_fits(&task, &history(all.clone()), &offered).unwrap();
        all.push(more_time(TaskState::Failed, &[("test", 120)]));
        assert_eq!(commit(&all), Ok("c0ffee".to_owned()));
        assert_eq!(history(all).goes_on_from, Some(1));
    }

    #[test]
    fn a_conversation_in_which_nothing_happened_leaves_the_commit_of_the_run_before() {
        let failed = changed(TaskState::Verifying, Trigger::CheckFailed);
        let Event::StateChanged(stop) = failed.clone() else {
            unreachable!("it is a change");
        };
        let back = || Event::StateChanged(StateChanged::back_to(stop.clone()));
        let mut all = ended();
        all.push(failed);

        for _ in 0..2 {
            all.push(talk());
            assert_eq!(commit(&all), Err(NO_COMMIT.to_owned()));
            all.push(back());
            assert_eq!(commit(&all), Ok("c0ffee".to_owned()));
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
            history(vec![created.clone(), Event::StateChanged(change)])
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
            let result = ensure_recheckable(&task(state), &history(vec![created.clone()]));
            assert_eq!(result.is_ok(), allowed, "{state}");
        }
        let error = ensure_recheckable(&task(TaskState::Failed), &rejection(rejected)).unwrap_err();
        assert!(
            error
                .to_string()
                .ends_with(" was rejected by the user, so it is not rechecked"),
            "{error}"
        );
        let result = ensure_recheckable(&task(TaskState::Failed), &rejection(approved));
        assert!(result.is_ok());
    }
}
