//! Running the checks of a task and deciding whether it passed. Only exit codes and timeouts decide
//! that, never what the agent said.
//!
//! First come those with [`OnFail::Fail`]. All of them run even if one fails. Those with
//! [`OnFail::Review`] run only if all of them passed, and one that does not pass is a signal.
//!
//! However a check ends, its whole process group is stopped before the next one starts. Before each
//! check, the worktree must still hold the commit to verify, and the settings that decide what Git
//! says about it must be the ones from before the agent. An earlier check may have changed them,
//! and the result would then belong to something that no commit has.
//!
//! A check whose result differs from an earlier one on the same code is a signal, so that running
//! checks until they pass does not hide a flaky test.
//!
//! A check whose last result on the same code timed out gets the directory of that run in
//! `NOOK_STOPPED_CHECK_DIR`, so that it can go on from where it stopped.
//!
//! The timeout of a check that waits for its turn ([`crate::system::exclusive`]), for memory
//! ([`crate::system::room`]), or for the start of its project ([stopped](crate::records::stop))
//! counts from its start.

use std::path::{Path, PathBuf};
use std::pin::{Pin, pin};
use std::sync::Arc;

use nook_protocol::event::{
    CheckOutcome, CheckResult, CheckStarted, CheckWaiting, ChecksPlanned, DiffSummary, OtherTask,
    PlannedCheck, RefsChanged, StateChanged, WaitsFor, WorktreePrepared,
};
use nook_protocol::limit;
use tokio::process::Command;
use tokio::task::spawn_blocking;

use crate::Error;
use crate::records::config::{self, Failure, LoadedConfig, OnFail};
use crate::records::status::CheckReport;
use crate::records::stop;
use crate::records::store::EventStore;
use crate::records::task::earlier_checks::EarlierChecks;
use crate::records::task::{Task, TaskId, TaskState};
use crate::records::task_log::{self, Step};
use crate::records::transition::Trigger;
use crate::repository::branch::ensure_at;
use crate::repository::prepared::made::LeftOut;
use crate::repository::project::ProjectName;
use crate::repository::task_git::TaskGit;
use crate::run::by_hand;
use crate::run::by_hand::files::{self, FilesAt};
use crate::run::interruption::lasting;
use crate::run::judgment::{self, EndedCheck, Facts, work_unfinished};
use crate::run::refs::{self, GitSettings};
use crate::run::step::{self, End, StepCommand, Surroundings};
use crate::run::test_files::{self, TestFiles};
use crate::system::environment::{CheckVariables, Environment};
use crate::system::error::{describe, describe_exit, describe_exit_code};
use crate::system::exclusive::{Line, Place};
use crate::system::room;
use crate::system::supervisor::Supervisor;

use with_daemon::stopped_too;

pub(crate) mod event;
mod test_output;
pub(crate) mod with_daemon;

#[derive(Debug, Clone, Copy)]
pub struct CheckRun<'a> {
    pub task: &'a Task,
    pub project: &'a ProjectName,
    /// For the files that the gates leave. `None` if nobody asks for them.
    pub place: Option<FilesAt<'a>>,
    /// Its `worktree` is the one that the worktree was prepared with, which a recheck takes from
    /// the events and not from the files.
    pub config: &'a LoadedConfig,
    pub prepared: Option<&'a WorktreePrepared>,
    pub commit: &'a str,
    /// Git in the worktree, opened before the agent started, or for a recheck by
    /// [`TaskGit::reopen`].
    pub git: &'a Arc<TaskGit>,
    /// The Git settings from before the agent started, or for a recheck from before its checks.
    pub settings: &'a Arc<GitSettings>,
    /// With the project's `[env]` applied.
    pub environment: &'a Environment,
    pub logs: &'a Path,
    /// Every check gets it as `NOOK_DIFF`.
    pub diff: &'a Path,
    pub changes: &'a DiffSummary,
    pub earlier: EarlierChecks<'a>,
    pub task_logs: &'a Path,
    /// The run before, if this one gives more time to the checks that did not finish in it.
    pub goes_on_from: Option<u32>,
    pub line: &'a Line,
}

#[derive(Debug)]
enum Plan<'a> {
    Keep(&'a CheckReport),
    /// `stopped` is the directory of the files that the same check left on the same code when it
    /// was stopped at its limit.
    Run {
        stopped: Option<PathBuf>,
    },
}

impl<'a> CheckRun<'a> {
    /// Of the results that count, only the last one on the same code matters: it can be kept, and
    /// if the check finished with it, nothing from before it is left to go on from.
    ///
    /// The result of an interrupted check is never kept. The files are those of the last check that
    /// timed out, whatever the interrupted ones after it did: its limit can be enough only for the
    /// rest.
    fn plan(&self, gate: &config::Gate) -> Plan<'a> {
        let env_hash = self.environment.hash().to_string();
        let same = |earlier: &CheckReport| {
            earlier.command.as_deref() == Some(gate.command.as_str())
                && earlier.result.commit == self.commit
                && earlier.result.env_hash == env_hash
        };
        let timed_out = |check: &CheckReport| check.result.outcome == CheckOutcome::TimedOut;
        let counted = self.earlier.counted.iter().rfind(|check| same(check));
        if let Some(last) = counted
            && self.goes_on_from == Some(last.run)
            && !timed_out(last)
        {
            return Plan::Keep(last);
        }
        // The interrupted checks of a run ended before those that count.
        let is_after = |check: &CheckReport| counted.is_none_or(|last| check.run > last.run);
        let interrupted = self.earlier.interrupted.iter();
        let after = interrupted.filter(|check| same(check) && is_after(check));
        let stopped = counted.into_iter().chain(after).rev();
        let mut dirs = stopped
            .filter(|check| timed_out(check))
            .map(|check| task_log::check_dir(self.task_logs, &check.step));
        Plan::Run {
            stopped: dirs.find(|dir| dir.is_dir()),
        }
    }
}

/// The returned task is Needs review, Passed, Failed, or Error. A failure of a check is not an
/// error here.
///
/// The files of the output are numbered because the name of a check can hold characters that a file
/// name cannot. Each check gets an empty directory as `NOOK_CHECK_DIR`, so that the files it writes
/// do not change the worktree.
///
/// The checks run code that the agent wrote, so `changed_refs` is awaited after the last one. A
/// changed setting moves the task to Error, and a changed ref is a signal.
pub async fn run(
    supervisor: &Supervisor,
    store: &mut EventStore,
    run: CheckRun<'_>,
    changed_refs: impl Future<Output = Result<RefsChanged, Error>>,
    cancel: impl Future<Output = ()>,
) -> Result<Task, Error> {
    let id = run.task.id;
    let end = |trigger: Trigger, reason: String| {
        tracing::info!(task = %id, %trigger, reason, "the checks ended");
        StateChanged::new(TaskState::Verifying, trigger, reason)
    };
    let gates = in_order(&run.config.config.gates);
    let planned = gates.iter().map(|gate| PlannedCheck {
        name: gate.name.clone(),
        on_fail: gate.on_fail,
    });
    let checks = planned.collect();
    store.record_checks_planned(id, ChecksPlanned { checks })?;
    let mut cancel = pin!(lasting(cancel));
    let ran = run_all(supervisor, store, &run, &gates, cancel.as_mut()).await;
    // The files of a gate that had its end are kept already, and later changes are not from it.
    let is_cut_off = store
        .history(id)?
        .runs
        .last()
        .is_some_and(|run| run.running.is_some());
    let place = run.place.as_ref().filter(|_| is_cut_off);
    // It is recorded before anybody can see that the task ends.
    let left = by_hand::left::look(store, run.git.common_dir(), id, place);
    let checks = match ran {
        Ok(ended) => {
            left.record(store).await;
            ended
        }
        Err((trigger, reason)) => {
            let ends = end(trigger, reason)?;
            // What follows can take longer than the daemon has if it stops. Without this, the next
            // one would run the checks again.
            store.keep_end(id, &ends);
            left.record(store).await;
            // Before the task ends, so that nobody sees it ended and its project not yet stopped.
            let noted = changed_refs.await;
            let noted = noted.and_then(|changed| refs::note(store, id, changed));
            let task = store.change_state(id, ends)?;
            return noted.map(|()| task);
        }
    };
    let task = refs::record(store, run.task.clone(), changed_refs.await?)?;
    if task.state != TaskState::Verifying {
        return Ok(task);
    }
    let failures: Vec<String> = checks
        .iter()
        .filter_map(|check| check.failure_with(OnFail::Fail))
        .collect();
    let (trigger, reason) = if !failures.is_empty() {
        let reason = format!("checks failed: {}", failures.join(", "));
        (Trigger::CheckFailed, reason)
    } else if let Some(unfinished) = unfinished_and_retried(store, id, &checks)? {
        (
            Trigger::WorkUnfinished,
            work_unfinished::describe(unfinished),
        )
    } else {
        let tests = match read_tests(&run).await {
            Ok(files) => files,
            Err(error) => {
                let reason = format!("could not compare the tests: {}", describe(&error));
                return store.change_state(id, end(Trigger::CheckNotStarted, reason)?);
            }
        };
        let (now, history) = (store.task(id)?, store.history(id)?);
        let risk = judgment::risk(run.changes, &run.config.config.risk, &history.scope);
        let asked_to_solve = history.was_asked_to_solve();
        // Those of earlier runs too, so that a recheck or a retry does not hide them.
        let ref_changes = history.runs.into_iter().flat_map(|run| run.ref_changes);
        let ref_changes: Vec<RefsChanged> = ref_changes.collect();
        let signals = judgment::signals(&Facts {
            changes: run.changes,
            checks: &checks,
            config: run.config,
            run: run.task.runs,
            risk: &risk,
            earlier: run.earlier,
            rust_files: &tests.rust,
            other_files: &tests.other,
            ref_changes: &ref_changes,
            notes: &history.unread_notes,
            unheard: &history.unheard,
            unfinished: history.unfinished,
            started_from: &now.earlier,
            base_conflict: now.base_conflict(),
            asked_to_solve,
        });
        judgment::judge(store, id, risk, signals)?
    };
    // Last, because every verdict is one about the commit.
    if let Err(error) = ensure_still_at(&run).await {
        let found = if failures.is_empty() {
            "no gate failed"
        } else {
            &reason
        };
        let reason = format!("{found}, but {}", describe(&error));
        return store.change_state(id, end(Trigger::CheckNotStarted, reason)?);
    }
    store.change_state(id, end(trigger, reason)?)
}

/// The run whose work may be unfinished, if nook goes on with it by itself, as after a run that its
/// limit ended. It does not if something waits for a person, who decides about all of it at once.
/// After a conversation or a recheck, that person is there.
fn unfinished_and_retried(
    store: &mut EventStore,
    id: TaskId,
    checks: &[EndedCheck],
) -> Result<Option<u32>, Error> {
    let history = store.history(id)?;
    let is_by_agent = history.agent_started() && !history.talks();
    let asks_for_review = |check: &EndedCheck| check.failure_with(OnFail::Review).is_some();
    let needs_person = !history.unread_notes.is_empty() || checks.iter().any(asks_for_review);
    let is_retried =
        is_by_agent && !needs_person && store.task(id)?.would_be_retried(Failure::Timeout);
    Ok(history.unfinished.filter(|_| is_retried))
}

/// Somebody can have committed since the last gate began.
async fn ensure_still_at(run: &CheckRun<'_>) -> Result<(), Error> {
    let (git, id, branch) = (run.git.clone(), run.task.id, run.task.branch.clone());
    let commit = run.commit.to_owned();
    spawn_blocking(move || ensure_at(git.common_dir(), id, &branch, &commit, "judged"))
        .await
        .expect("reading the branch does not panic")
}

async fn read_tests(run: &CheckRun<'_>) -> Result<TestFiles, Error> {
    let (git, changes) = (run.git.clone(), run.changes.clone());
    let commit = run.commit.to_owned();
    spawn_blocking(move || test_files::read(&git, &changes, &commit))
        .await
        .expect("reading the tests does not panic")
}

fn in_order(gates: &[config::Gate]) -> Vec<&config::Gate> {
    let mut gates: Vec<_> = gates.iter().collect();
    // Stable, so the order of the settings is kept otherwise.
    gates.sort_by_key(|gate| gate.on_fail);
    gates
}

async fn run_all(
    supervisor: &Supervisor,
    store: &mut EventStore,
    run: &CheckRun<'_>,
    gates: &[&config::Gate],
    mut cancel: Pin<&mut impl Future<Output = ()>>,
) -> Result<Vec<EndedCheck>, (Trigger, String)> {
    let mut ended: Vec<EndedCheck> = Vec::new();
    let mut failed = false;
    for (number, check) in (1..).zip(gates) {
        if failed && check.on_fail == OnFail::Review {
            break;
        }
        let stopped = match run.plan(check) {
            Plan::Keep(earlier) => {
                let kept = keep(store, run, check, earlier).map_err(|error| {
                    let reason = format!("could not keep the result of {:?}", check.name);
                    (
                        Trigger::CheckNotStarted,
                        format!("{reason}: {}", describe(&error)),
                    )
                })?;
                failed |= kept.failure_with(OnFail::Fail).is_some();
                ended.push(kept);
                continue;
            }
            Plan::Run { stopped } => stopped,
        };
        let ran = run_one(
            supervisor,
            store,
            run,
            number,
            check,
            stopped,
            cancel.as_mut(),
        )
        .await;
        match ran {
            Ok(check) => {
                failed |= check.failure_with(OnFail::Fail).is_some();
                ended.push(check);
            }
            Err(error @ Error::Interrupted { .. }) => {
                return Err((Trigger::Interrupted, describe(&error)));
            }
            Err(error) => {
                return Err((
                    Trigger::CheckNotStarted,
                    format!(
                        "could not run the check {:?}: {}",
                        check.name,
                        describe(&error)
                    ),
                ));
            }
        }
    }
    Ok(ended)
}

/// The name and `on_fail` are those of `gate`, because the settings can have changed since then,
/// and this run is judged by its own.
fn keep(
    store: &mut EventStore,
    run: &CheckRun<'_>,
    gate: &config::Gate,
    earlier: &CheckReport,
) -> Result<EndedCheck, Error> {
    let result = CheckResult {
        name: gate.name.clone(),
        on_fail: gate.on_fail,
        taken_from: Some(earlier.result.taken_from.unwrap_or(earlier.run)),
        ..earlier.result.clone()
    };
    let failure =
        (result.outcome != CheckOutcome::Passed).then(|| describe_exit_code(result.exit_code));
    tracing::info!(task = %run.task.id, check = result.name, "a check kept its result");
    store.record_check(run.task.id, result.clone())?;
    Ok(EndedCheck { result, failure })
}

/// The `number` counts from 1. `stopped` is the directory of the files of the run that was stopped
/// at its limit.
async fn run_one(
    supervisor: &Supervisor,
    store: &mut EventStore,
    run: &CheckRun<'_>,
    number: usize,
    check: &config::Gate,
    stopped: Option<PathBuf>,
    mut cancel: Pin<&mut impl Future<Output = ()>>,
) -> Result<EndedCheck, Error> {
    let position = CheckStarted {
        name: check.name.clone(),
        number: u32::try_from(number).unwrap_or(u32::MAX),
        total: u32::try_from(run.config.config.gates.len()).unwrap_or(u32::MAX),
    };
    // A check that left no files has to do all its work again.
    let left = stopped.as_ref().and_then(|dir| dir.read_dir().ok());
    let went_on = left.is_some_and(|mut files| files.next().is_some());
    let (_turn, command) = loop {
        let mut turn = if check.exclusive {
            Some(wait_for_turn(supervisor, store, run, &position, cancel.as_mut()).await?)
        } else {
            None
        };
        let (id, cancelled) = (run.task.id, cancel.as_mut());
        if run.config.config.wait_for_memory
            && wait_for_memory(supervisor, store, id, &position, cancelled, &mut turn).await?
        {
            continue;
        }
        // Here, because the gate can have waited.
        files::hold_if_changed(store, run.task.id, run.place.as_ref()).await;
        let (git, settings) = (run.git.clone(), run.settings.clone());
        let commit = run.commit.to_owned();
        let left_out = LeftOut::new(&run.config.config.worktree, run.prepared);
        let compare = move || {
            settings.ensure_unchanged(&git)?;
            git.ensure_matches(&commit, &left_out)
        };
        spawn_blocking(compare)
            .await
            .expect("comparing the worktree does not panic")?;
        let command = command(run, number, check, stopped.as_deref())?;
        match store.record_check_started(run.task.id, position.clone()) {
            // The checks of the other projects go on meanwhile.
            Err(Error::ProjectStopped { .. }) => drop(turn),
            recorded => {
                recorded?;
                break (turn, command);
            }
        }
        let step = step_name(&check.name);
        stop::wait_until_started(supervisor, store, &step, cancel.as_mut()).await?;
    };
    let ended = step::run(
        supervisor,
        store,
        run.task.id,
        command,
        check.timeout,
        cancel.as_mut(),
    )
    .await?;
    if ended.daemon_stopping {
        return Err(Error::daemon_stopping());
    }
    ended.stopped?;
    let (outcome, exit_code, failure) = match ended.end? {
        End::Exited(status) if status.success() => (CheckOutcome::Passed, status.code(), None),
        End::Exited(status) => (
            CheckOutcome::Failed,
            status.code(),
            Some(describe_exit(status)),
        ),
        End::TimedOut => (
            CheckOutcome::TimedOut,
            None,
            Some(format!("did not finish in {}", limit::show(check.timeout))),
        ),
        End::Interrupted | End::Finished => return Err(interrupted(&check.name)),
    };
    files::keep(store, run.task.id, run.place.as_ref()).await?;
    // The result would say something about the gate that is not so.
    if failure.is_some() && stopped_too(supervisor, store, run.task.id, cancel).await {
        return Err(Error::daemon_stopping());
    }
    let duration = ended.duration;
    tracing::info!(task = %run.task.id, check = check.name, ?outcome, ?duration, "a check ended");
    let result = CheckResult {
        name: check.name.clone(),
        on_fail: check.on_fail,
        outcome,
        exit_code,
        duration,
        commit: run.commit.to_owned(),
        config_commit: run.config.config_commit.clone(),
        env_hash: run.environment.hash().to_string(),
        timeout: check.timeout,
        taken_from: None,
        went_on,
        ran_no_test: outcome == CheckOutcome::Passed && ran_no_test(run, number).await,
    };
    store.record_check(run.task.id, result.clone())?;
    Ok(EndedCheck { result, failure })
}

async fn ran_no_test(run: &CheckRun<'_>, number: usize) -> bool {
    let log = task_log::log_of(run.logs, Step::Check(number));
    let read = spawn_blocking(move || test_output::ran_no_test(&log)).await;
    read.expect("reading a log does not panic")
        .unwrap_or_else(|error| {
            tracing::warn!(task = %run.task.id, %error, "could not read the log of a check");
            false
        })
}

/// The check has its turn until the returned place is dropped.
async fn wait_for_turn(
    supervisor: &Supervisor,
    store: &mut EventStore,
    run: &CheckRun<'_>,
    position: &CheckStarted,
    mut cancel: Pin<&mut impl Future<Output = ()>>,
) -> Result<Place, Error> {
    let place = run.line.join((run.project.clone(), run.task.id));
    while let Some(holder) = place.waits_for() {
        let waiting = CheckWaiting {
            name: position.name.clone(),
            number: position.number,
            total: position.total,
            waits_for: WaitsFor::Task(OtherTask::seen_from(run.project, &holder)),
        };
        let _rests = supervisor.room().rest();
        tracing::info!(task = %run.task.id, "{waiting}");
        store.record_check_waiting(run.task.id, waiting)?;
        tokio::select! {
            // A check whose task was stopped never starts, even if its turn comes then.
            biased;
            () = cancel.as_mut() => return Err(interrupted(&position.name)),
            () = place.ended(&holder) => {}
        }
        // The shutdown has stopped the check that had the turn.
        if supervisor.is_stopping() {
            return Err(Error::daemon_stopping());
        }
    }
    Ok(place)
}

/// Returns whether it gave back its `turn` for that, see [`room::wait_for_memory`].
async fn wait_for_memory(
    supervisor: &Supervisor,
    store: &mut EventStore,
    id: TaskId,
    position: &CheckStarted,
    cancel: Pin<&mut impl Future<Output = ()>>,
    turn: &mut Option<Place>,
) -> Result<bool, Error> {
    let tell = || {
        let waiting = CheckWaiting {
            name: position.name.clone(),
            number: position.number,
            total: position.total,
            waits_for: WaitsFor::MEMORY,
        };
        tracing::info!(task = %id, "{waiting}");
        store.record_check_waiting(id, waiting)
    };
    let step = || step_name(&position.name);
    room::wait_for_memory(supervisor, step, cancel, turn, tell).await
}

fn interrupted(check: &str) -> Error {
    Error::Interrupted {
        step: step_name(check),
    }
}

fn step_name(check: &str) -> String {
    format!("the check {check:?}")
}

fn command(
    run: &CheckRun<'_>,
    number: usize,
    check: &config::Gate,
    stopped: Option<&Path>,
) -> Result<StepCommand<'static>, Error> {
    let mut command = Command::new("/bin/sh");
    command.args(["-c", &check.command]);
    let step = task_log::check_step(number);
    let dir = task_log::check_dir(run.logs, &step);
    let surroundings = Surroundings {
        task: run.task,
        project: run.project,
        environment: run.environment,
        logs: run.logs,
        check: Some(CheckVariables {
            diff: run.diff,
            dir: &dir,
            stopped,
        }),
    };
    let command = surroundings.apply(command, &step, None)?;
    task_log::create_check_dir(&dir)?;
    Ok(command)
}

#[cfg(test)]
mod tests;
