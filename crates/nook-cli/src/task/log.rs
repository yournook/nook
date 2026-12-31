//! `nook task log`: print what a step of a task printed, or what its agent did.

use std::thread::sleep;
use std::time::{Duration, SystemTime};

use anyhow::{Context, bail};
use clap::{ArgGroup, Args};
use nook_client::text::{age, one_line};
use nook_core::records::status::{AgentReport, OperationsLog, StepLog};
use nook_core::records::task::TaskId;
use nook_core::records::task_log::operations::{LoggedOperation, LoggedOperations, read};
use nook_core::run::operation::{Answer, OperationEnd};
use nook_core::service::task_text::{Stream, TaskText};

use crate::Here;
use crate::status::table;
use crate::terminal::{self, Copier};

/// How often [`log`] looks for new output while it follows a step.
const FOLLOW_INTERVAL: Duration = Duration::from_millis(200);

/// Print what a step of a task printed, or list the steps that have a log.
///
/// A step is setup, the agent, a check, or the teardown. Only its standard
/// output is printed, unless you give --stderr.
///
/// If the output is a terminal, control characters are shown escaped,
/// because the log comes from the agent. Otherwise every byte is printed as
/// it is, for example into a pager: `nook task log 1 agent | less`.
///
/// With --operations, print what the agent told nook that it was about to do:
/// how long ago, what kind of operation, how it ended or that nook refused it,
/// and what it was about. Only an agent whose `kind` has hooks tells that. A
/// command can have a secret in it. Control characters are always escaped.
#[derive(Debug, Args)]
#[command(group(ArgGroup::new("what").args(["step", "operations"])))]
pub struct LogArgs {
    /// The ID of the task.
    task_id: TaskId,
    /// `setup`, `agent`, `teardown`, the name of a check, or the ID of a step
    /// such as `check-1`, or `run-2/check-1` for the second run [default: list
    /// the steps].
    step: Option<String>,
    /// Print the operations of the agent instead.
    #[arg(long)]
    operations: bool,
    /// The number of the run [default: the latest run that has the step or the
    /// operations].
    #[arg(long, value_name = "N", requires = "what")]
    run: Option<u32>,
    /// Print the standard error of the step instead.
    #[arg(long, requires = "step")]
    stderr: bool,
    /// Go on printing what is added until the step ends.
    #[arg(long, requires = "step")]
    follow: bool,
}

/// Prints a log of the task, or without a step the steps that have one.
pub fn log(here: &mut Here, args: LogArgs) -> anyhow::Result<()> {
    let LogArgs {
        task_id: id,
        step,
        operations,
        run,
        stderr,
        follow,
    } = args;
    let details = here.recorded(id)?;
    let project = here.name();
    if operations {
        let (run, log) = choose_operations(id, details.runs, &details.agent_runs, run)?;
        let text = TaskText::Operations { run, from: 0 };
        let lines = here.connection.read_text(project, id, text)?;
        let logged =
            read(lines).with_context(|| format!("could not read {}", log.file.display()))?;
        return terminal::print(&operations_text(&logged, SystemTime::now()));
    }
    let logs = &details.logs;
    let Some(step) = step else {
        if logs.is_empty() {
            return terminal::print(&format!("task {id} has no logs\n"));
        }
        let lines: String = logs.iter().map(|log| label(log) + "\n").collect();
        return terminal::print(&lines);
    };
    let log = choose(id, details.runs, logs, &step, run)?;
    let mut copier = Copier::new();
    let mut from = 0;
    let mut copy = |here: &mut Here, only_settled| {
        let text = TaskText::Log {
            step: log.step.clone(),
            stream: if stderr {
                Stream::Stderr
            } else {
                Stream::Stdout
            },
            from,
            only_settled,
        };
        let mut added = here.connection.read_text(project.clone(), id, text)?;
        let went_on = copier.copy(&mut added)?;
        from = if added.restarts { 0 } else { from } + added.read;
        anyhow::Ok(went_on)
    };
    if follow {
        // Asked before each copy, so that the last one gets everything.
        while here
            .recorded(id)
            .with_context(|| format!("lost track of task {id}"))?
            .logs
            .iter()
            .any(|now| now.step == log.step && !now.ended)
        {
            if copy(here, true)?.is_break() {
                return Ok(());
            }
            sleep(FOLLOW_INTERVAL);
        }
    }
    if copy(here, false)?.is_break() {
        return Ok(());
    }
    copier.finish()
}

/// The operations of the agent in `run`, or else in the latest one of `reports` that has
/// some, and the number of that run. The task `id` has had `runs` runs. The error says what
/// there is instead.
fn choose_operations(
    id: TaskId,
    runs: u32,
    reports: &[AgentReport],
    run: Option<u32>,
) -> anyhow::Result<(u32, &OperationsLog)> {
    let of_run = in_run(id, runs, run)?;
    let having = || {
        let reports = reports.iter();
        reports.filter_map(|report| Some((report.run, report.operations.log.as_ref()?)))
    };
    let chosen = having().rfind(|(number, _)| run.is_none_or(|run| run == *number));
    if let Some(chosen) = chosen {
        return Ok(chosen);
    }
    let missing = format!("task {id} has no list of operations{of_run}");
    let having: Vec<_> = having().map(|(run, _)| run.to_string()).collect();
    if having.is_empty() {
        bail!(
            "{missing}: its agent has not started, has no `kind` that tells nook what it does, \
             or its logs were deleted"
        );
    }
    bail!("{missing}; the runs with one are: {}", having.join(", "));
}

/// A row for each operation of `logged`: how long ago, what kind, what became of it, and
/// what it was about, with the reason if Nook refused it.
fn operations_text(logged: &LoggedOperations, now: SystemTime) -> String {
    let row = |logged: &LoggedOperation| {
        let (kind, about) = logged.operation.describe();
        let (outcome, reason) = match (&logged.answer, logged.end) {
            (Answer::Refuse(refusal), _) => ("refused", format!("  ({})", refusal.reason)),
            (Answer::Allow, Some(OperationEnd::Succeeded)) => ("succeeded", String::new()),
            (Answer::Allow, Some(OperationEnd::Failed)) => ("failed", String::new()),
            (Answer::Allow, None) => ("allowed", String::new()),
        };
        [
            format!("{} ago", age(logged.at, now)),
            kind.to_owned(),
            outcome.to_owned(),
            one_line(&format!("{about}{reason}")),
        ]
    };
    let rows: Vec<_> = logged.operations.iter().map(row).collect();
    let mut text = table("", &rows);
    if rows.is_empty() {
        text += "the agent told nook about no operation\n";
    }
    if logged.is_cut {
        text += "there were more operations, but the list was full\n";
    }
    text
}

/// The words for `run` in an error about the task `id`, which has had `runs` runs. That
/// there is no such run is an error itself.
fn in_run(id: TaskId, runs: u32, run: Option<u32>) -> anyhow::Result<String> {
    let Some(run) = run else {
        return Ok(String::new());
    };
    if !(1..=runs).contains(&run) {
        let existing: Vec<_> = (1..=runs).map(|run| run.to_string()).collect();
        bail!(
            "task {id} has no run {run}; its runs are: {}",
            existing.join(", ")
        );
    }
    Ok(format!(" in run {run}"))
}

/// The log of `step` in `run`, or else in the latest run that has it. `logs` are those
/// of the task `id`, which has had `runs` runs. The error says what there is instead.
fn choose<'a>(
    id: TaskId,
    runs: u32,
    logs: &'a [StepLog],
    step: &str,
    run: Option<u32>,
) -> anyhow::Result<&'a StepLog> {
    let of_run = in_run(id, runs, run)?;
    if let Some(log) = find(logs, step, run) {
        return Ok(log);
    }
    let missing = format!("task {id} has no log of {step:?}{of_run}");
    if logs.is_empty() {
        bail!("{missing}: no step of it has a log");
    }
    let having: Vec<_> = (1..=runs)
        .filter(|&run| find(logs, step, Some(run)).is_some())
        .map(|run| run.to_string())
        .collect();
    if !having.is_empty() {
        bail!("{missing}; the runs with one are: {}", having.join(", "));
    }
    let existing: Vec<_> = logs.iter().map(label).collect();
    bail!(
        "{missing}; the steps with a log are: {}",
        existing.join(", ")
    );
}

/// The log of the step called `step`, only in `run` if that is given: the latest one
/// with that name, or else the one with that ID. A name comes before an ID, because a
/// check can be called `check-2` and not be the second one. With `run`, the ID can be
/// without its `run-2/` and `pass-2/`, as only the last checks of a run are in `logs`.
fn find<'a>(logs: &'a [StepLog], step: &str, run: Option<u32>) -> Option<&'a StepLog> {
    let in_run = || {
        logs.iter()
            .filter(move |log| run.is_none_or(|run| log.run == run))
    };
    let end = format!("/{step}");
    let has_id = |log: &&StepLog| log.step == step || (run.is_some() && log.step.ends_with(&end));
    in_run()
        .rfind(|log| log.name == step)
        .or_else(|| in_run().find(has_id))
}

/// The name of the step, with its ID if that differs.
fn label(log: &StepLog) -> String {
    let name = one_line(&log.name);
    if log.name == log.step {
        name
    } else {
        format!("{name} ({})", one_line(&log.step))
    }
}

#[cfg(test)]
mod tests;
