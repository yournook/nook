//! Telling the status of a task from its events and its files. The types are in
//! `nook-protocol`.

use std::path::Path;
use std::time::SystemTime;
use std::{fs, io};

use nook_protocol::event::{CheckOutcome, CheckResult};

use crate::Error;
use crate::records::config::OnFail;
use crate::records::note::{self, LastMessage};
use crate::records::store::EventStore;
use crate::records::task::history::{History, Run};
use crate::records::task::{Task, TaskId, TaskState};
use crate::records::task_log::{self, LogFiles, Step, operations};

pub use nook_protocol::status::*;

/// Reads the details of task `id`, whose log directory is `logs`.
///
/// # Errors
///
/// Returns [`Error::TaskNotFound`] if there is no such task. Also fails as
/// [`EventStore::events`] does.
pub(crate) fn details(store: &EventStore, logs: &Path, id: TaskId) -> Result<TaskDetails, Error> {
    Ok(details_and(store, logs, id, |_, _| ())?.0)
}

/// Like [`details`], with what `also` finds out from the task and its history as they were read
/// for that.
///
/// # Errors
///
/// Fails as [`details`] does.
pub(crate) fn details_and<T>(
    store: &EventStore,
    logs: &Path,
    id: TaskId,
    also: impl FnOnce(&Task, &History) -> T,
) -> Result<(TaskDetails, T), Error> {
    // Read before the events, so that a task that ends meanwhile is never
    // reported as ended without its last results.
    let task = store.task(id)?;
    let history = store.history(id)?;
    let reports = store.issue_reports_of(id)?;
    let number = task.issue_number();
    let problems = reports.iter().filter_map(|it| it.describe_problem(number));
    let problems: Vec<_> = problems.collect();
    let also = also(&task, &history);
    let details = TaskDetails {
        issue_write_failed: (!problems.is_empty()).then(|| problems.join("; ")),
        ..describe(task, logs, history)
    };
    Ok((details, also))
}

/// Describes `task`, whose log directory is `logs`. `history` ends with its state. Only
/// [`details`] says whether its issue could be written to, and only the
/// [scheduler](crate::service::scheduler::Scheduler::task_details) whether it can be resumed, and
/// what keeps a rule from dropping it.
pub(crate) fn describe(task: Task, logs: &Path, history: History) -> TaskDetails {
    // The log of a run in which the user talked to the agent holds what its terminal showed.
    let talks: Vec<u32> = { (1..).zip(&history.runs) }
        .filter_map(|(number, run)| run.talks.then_some(number))
        .collect();
    let mut details = outline(task, logs, history);
    for report in &mut details.agent_runs {
        report.operations.log = operations(&task_log::run_dir(logs, report.run));
        if !talks.contains(&report.run) {
            report.last_message = last_message(report.run, &details.logs);
        }
    }
    details
}

/// Like [`describe`], without what the agents said and did, which is only in large files.
pub(crate) fn outline(task: Task, logs: &Path, history: History) -> TaskDetails {
    let (runs, interactive) = (history.run(), history.talks());
    let began_again = history.began_again();
    let (unfinished_checks, logs) = by_run(&history, logs, &task);
    let agent_runs = history.agent_runs;
    let last = agent_runs.last().cloned();
    let (agent, prompt, agent_prompt) = last.map_or((None, None, None), |last| {
        (Some(last.agent), last.prompt, last.agent_prompt)
    });
    let pulled = history.runs.iter().flat_map(Run::pulled).collect();
    let found = history.found;
    TaskDetails {
        began_again,
        stops: history.stops,
        worktree: task.worktree.clone(),
        pull_request: task.pull_request.clone(),
        pull_request_status: task.pull_request_status.clone(),
        pull_request_unreachable: task.pull_request_unreachable.clone(),
        push_failed: task.push_failed.clone(),
        issue_write_failed: None,
        update_conflict: task.update_conflict.clone(),
        other_verdict: Some(task.verdict_state()).filter(|&state| state != task.state),
        issue: task.issue.clone(),
        issue_change: task.issue_change.clone(),
        runs,
        back_in_run: history.back_in_run,
        settled_in_run: (found.run != runs).then_some(found.run),
        cannot_resume: None,
        if_resumed: None,
        task: task.into(),
        agent,
        interactive,
        prompt,
        scope: history.scope,
        agent_prompt,
        agent_runs,
        asked: history.asked,
        start: history.base_commit.map(|commit| StartedAt {
            commit,
            contains: history.contains,
        }),
        commit: found.commit,
        commits_by_hand: history.commits_by_hand,
        has_base_commits: history.has_base_commits,
        worktree_now: None,
        checks: history.checks,
        unfinished_checks,
        limits: history.limits,
        risk: found.risk,
        signals: found.signals,
        decision: found.decision,
        diff: found.diff,
        left_running: history.left_running,
        pulled,
        made_by_setup: { history.placed.and_then(|placed| placed.made) }
            .map_or_default(|made| made.entries),
        kept_output: Vec::new(),
        gate_runs_since: gate_runs_since(&logs),
        logs,
    }
}

/// When the last gate of `logs` began, if it has not ended. Its log is created right before it
/// starts.
fn gate_runs_since(logs: &[StepLog]) -> Option<SystemTime> {
    let log = logs.iter().rfind(|log| !log.ended && log.is_gate())?;
    let file = fs::metadata(&log.stdout).ok()?;
    file.created().ok()
}

/// The last message of the agent of run `run`, if it has ended and its log is in `logs`.
fn last_message(run: u32, logs: &[StepLog]) -> Option<LastMessage> {
    let step = task_log::step_id(run, &Step::Agent.id());
    let log = logs.iter().find(|log| log.step == step && log.ended)?;
    note::last_message(&log.stdout).unwrap_or_else(|error| {
        tracing::error!(path = %log.stdout.display(), %error, "could not read a task log");
        None
    })
}

/// The operations in `logs`, the directory of one run, if the file with them is there.
fn operations(logs: &Path) -> Option<OperationsLog> {
    let file = operations::path(logs);
    match operations::count(&file) {
        Ok((total, is_cut)) => Some(OperationsLog {
            total,
            is_cut,
            file,
        }),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => {
            tracing::error!(path = %file.display(), %error, "could not read the operations");
            None
        }
    }
}

/// The checks without a result and the logs of every run of `task`, whose log directory is
/// `logs`.
fn by_run(history: &History, logs: &Path, task: &Task) -> (Vec<UnfinishedCheck>, Vec<StepLog>) {
    let (mut all_unfinished, mut all_logs) = (Vec::new(), Vec::new());
    for (number, run) in (1..).zip(&history.runs) {
        let ended = history.checks.iter().filter(|check| check.run == number);
        let ended: Vec<_> = ended.map(|check| &check.result).collect();
        // Only the last run can still be going on.
        let current = (number == history.run()).then_some(task);
        let dir = task_log::run_dir(logs, number);
        let checks = run.check_logs(&dir);
        let mut files = task_log::existing(&dir);
        if checks != dir {
            // The logs of the checks that were interrupted stay, but say nothing about these.
            files.retain(|log| !matches!(log.step, Step::Check(_)));
            let at = files.iter().position(|log| log.step == Step::Teardown);
            let at = at.unwrap_or(files.len());
            files.splice(at..at, task_log::existing(&checks));
        }
        all_unfinished.extend(unfinished_checks(number, run, &ended, &files, current));
        let state = current.map(|task| task.state);
        // In a recheck and a conversation, the setup can run in the state of the next step.
        let is_set_up = run.is_set_up || files.iter().any(|files| files.step != Step::Setup);
        let files = files.into_iter();
        let logs = files.map(|files| step_log(files, number, run, &ended, is_set_up, state));
        all_logs.extend(logs);
    }
    (all_unfinished, all_logs)
}

/// The planned checks of `run`, the `number`th, that have no result. `ended` are those of
/// the others, `files` its logs, and `current` is the task if the run is the last one, and
/// `None` if it is over.
fn unfinished_checks(
    number: u32,
    run: &Run,
    ended: &[&CheckResult],
    files: &[LogFiles],
    current: Option<&Task>,
) -> Vec<UnfinishedCheck> {
    let is_over = current.is_none_or(|task| task.state.is_finished());
    let waiting = current.and_then(|task| task.waiting_check.as_ref());
    let waiting = waiting.and_then(|waiting| usize::try_from(waiting.number).ok());
    let has_failed = ended
        .iter()
        .any(|check| check.on_fail == OnFail::Fail && check.outcome != CheckOutcome::Passed);
    let next = ended.len() + 1;
    let state_of = |position: usize, on_fail: OnFail| {
        // A log can be newer than the events.
        let has_started = (position == next && run.running.is_some())
            || files.iter().any(|log| log.step == Step::Check(position));
        match (has_started, is_over) {
            (true, true) => UnfinishedState::Stopped,
            (true, false) => UnfinishedState::Running,
            (false, true) => UnfinishedState::DidNotRun,
            (false, false) if waiting == Some(position) => UnfinishedState::Waiting,
            (false, false) if has_failed && on_fail == OnFail::Review => UnfinishedState::DidNotRun,
            (false, false) => UnfinishedState::ToCome,
        }
    };
    let planned = (1..).zip(&run.planned).skip(ended.len());
    planned
        .map(|(position, check)| UnfinishedCheck {
            step: task_log::step_id(number, &run.check_step(position)),
            run: number,
            name: check.name.clone(),
            state: state_of(position, check.on_fail),
        })
        .collect()
}

/// Describes the log `files` of a step of `run`, the `number`th. `ended` are the results of
/// its checks, `is_set_up` says whether something came after its setup, and `state` is the
/// state of the task if the run is the last one, and `None` if it is over.
fn step_log(
    files: LogFiles,
    number: u32,
    run: &Run,
    ended: &[&CheckResult],
    is_set_up: bool,
    state: Option<TaskState>,
) -> StepLog {
    use TaskState::{Preparing, Running, Verifying};

    let LogFiles {
        step,
        stdout,
        stderr,
    } = files;
    // A log can be newer than `state`, so a step has ended only if the task is
    // past it, not merely somewhere else.
    let past = |active: &[TaskState]| {
        state.is_none_or(|state| !state.is_pending() && !active.contains(&state))
    };
    let (name, ended) = match step {
        Step::Setup => (
            Some("setup"),
            is_set_up || past(&[Preparing, Running, Verifying]),
        ),
        Step::Agent => (Some("agent"), past(&[Preparing, Running])),
        Step::Check(position) => {
            let is_next = position == ended.len() + 1;
            let ended = ended.get(position - 1).map(|check| &*check.name);
            (
                ended.or(run.running.as_deref().filter(|_| is_next)),
                ended.is_some() || past(&[Preparing, Running, Verifying]),
            )
        }
        // The task is closed right after it.
        Step::Teardown => (Some("teardown"), state.is_none_or(TaskState::is_closed)),
    };
    let step = match step {
        Step::Check(position) => run.check_step(position),
        Step::Setup | Step::Agent | Step::Teardown => step.id(),
    };
    let step = task_log::step_id(number, &step);
    StepLog {
        name: name.map_or_else(|| step.clone(), str::to_owned),
        run: number,
        ended,
        step,
        stdout,
        stderr,
    }
}

#[cfg(test)]
mod tests;
