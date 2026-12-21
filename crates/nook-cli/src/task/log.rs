//! `nook task log`: print what a step of a task printed.

use std::io::Read;
use std::thread::sleep;
use std::time::Duration;

use anyhow::{Context, bail};
use clap::builder::TypedValueParser;
use clap::{Args, value_parser};
use nook_client as client;
use nook_client::text::one_line;
use nook_core::paths::NookDir;
use nook_core::project::Registry;
use nook_core::status::StepLog;
use nook_core::task::TaskId;
use nook_core::task_log::SETTLED;

use super::open;
use crate::current_project;
use crate::terminal::{self, Copier};

/// How often [`log`] looks for new output while it follows a step.
const FOLLOW_INTERVAL: Duration = Duration::from_millis(200);

/// Print what a step of a task printed, or list the steps that have a log.
///
/// A step is setup, the agent, or a check. Only its standard output is
/// printed, unless you give --stderr.
///
/// If the output is a terminal, control characters are shown escaped,
/// because the log comes from the agent. Otherwise every byte is printed as
/// it is, for example into a pager: `nook task log 1 agent | less`.
#[derive(Debug, Args)]
pub struct LogArgs {
    /// The ID of the task.
    #[arg(value_parser = value_parser!(u64).try_map(TaskId::try_from))]
    task_id: TaskId,
    /// `setup`, `agent`, the name of a check, or the ID of a step such as
    /// `check-1`, or `run-2/check-1` for the second run [default: list the
    /// steps].
    step: Option<String>,
    /// The number of the run [default: the latest run that has the step].
    #[arg(long, value_name = "N", requires = "step")]
    run: Option<u32>,
    /// Print the standard error of the step instead.
    #[arg(long, requires = "step")]
    stderr: bool,
    /// Go on printing what is added until the step ends.
    #[arg(long, requires = "step")]
    follow: bool,
}

/// Which log [`log`] prints, and how.
struct LogChoice {
    /// The name of the step, or its ID such as `check-1` or `run-2/check-1`.
    step: String,
    /// The number of the run, or `None` for the latest one that has the step.
    run: Option<u32>,
    stderr: bool,
    /// Whether to go on until the step ends.
    follow: bool,
}

/// Prints a log of the task `id` of the project of the current directory, or
/// without `choice` the steps that have one.
pub fn log(args: LogArgs) -> anyhow::Result<()> {
    let LogArgs {
        task_id: id,
        step,
        run,
        stderr,
        follow,
    } = args;
    let choice = step.map(|step| LogChoice {
        step,
        run,
        stderr,
        follow,
    });
    let nook = NookDir::from_home()?;
    let project = current_project(&Registry::load(&nook)?)?.name;
    let mut connection = client::connect(&nook)?;
    let details = connection.task_details(project.clone(), id)?;
    let logs = &details.logs;
    let Some(choice) = choice else {
        if logs.is_empty() {
            return terminal::print(&format!("task {id} has no logs\n"));
        }
        let lines: String = logs.iter().map(|log| label(log) + "\n").collect();
        return terminal::print(&lines);
    };
    let log = choose(id, details.runs, logs, &choice.step, choice.run)?;
    let path = if choice.stderr {
        &log.stderr
    } else {
        &log.stdout
    };
    let mut file = open(path)?;
    let mut copier = Copier::new();
    if choice.follow {
        let mut settled = file.by_ref().take(SETTLED);
        // Asked before each copy, so that the last one gets everything.
        while connection
            .task_details(project.clone(), id)
            .with_context(|| format!("lost track of task {id}"))?
            .logs
            .iter()
            .any(|now| now.step == log.step && !now.ended)
        {
            if copier.copy(&mut settled)?.is_break() {
                return Ok(());
            }
            sleep(FOLLOW_INTERVAL);
        }
    }
    if copier.copy(&file)?.is_break() {
        return Ok(());
    }
    copier.finish()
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
    if let Some(run) = run
        && !(1..=runs).contains(&run)
    {
        let existing: Vec<_> = (1..=runs).map(|run| run.to_string()).collect();
        bail!(
            "task {id} has no run {run}; its runs are: {}",
            existing.join(", ")
        );
    }
    if let Some(log) = find(logs, step, run) {
        return Ok(log);
    }
    let of_run = run.map_or_else(String::new, |run| format!(" in run {run}"));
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
/// without its `run-2/`.
fn find<'a>(logs: &'a [StepLog], step: &str, run: Option<u32>) -> Option<&'a StepLog> {
    let in_run = || {
        logs.iter()
            .filter(move |log| run.is_none_or(|run| log.run == run))
    };
    let has_id = |log: &&StepLog| {
        log.step == step || (run.is_some() && log.step.rsplit('/').next() == Some(step))
    };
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
        format!("{name} ({})", log.step)
    }
}

#[cfg(test)]
mod tests {
    use nook_core::status::StepLog;
    use nook_core::task::TaskId;

    use super::choose;

    fn log(run: u32, step: &str, name: &str) -> StepLog {
        StepLog {
            step: step.to_owned(),
            run,
            name: name.to_owned(),
            ended: true,
            stdout: format!("{step}.stdout").into(),
            stderr: format!("{step}.stderr").into(),
        }
    }

    /// The logs of a task whose second run was a recheck, and whose third has none yet.
    fn logs() -> Vec<StepLog> {
        vec![
            log(1, "setup", "setup"),
            log(1, "agent", "agent"),
            log(1, "check-1", "fmt"),
            log(1, "check-2", "test"),
            // Not the second check.
            log(1, "check-3", "check-2"),
            log(2, "run-2/check-1", "fmt"),
            log(2, "run-2/check-2", "lint"),
        ]
    }

    /// The ID of the step whose log is chosen, or the error.
    fn chosen(logs: &[StepLog], step: &str, run: Option<u32>) -> Result<String, String> {
        let id = TaskId::new(7).expect("the ID is valid");
        choose(id, 3, logs, step, run)
            .map(|log| log.step.clone())
            .map_err(|error| error.to_string())
    }

    #[test]
    fn the_log_is_of_the_given_run_or_else_of_the_latest_that_has_the_step() {
        for (step, run, expected) in [
            ("setup", None, "setup"),
            ("setup", Some(1), "setup"),
            ("agent", None, "agent"),
            ("fmt", None, "run-2/check-1"),
            ("fmt", Some(1), "check-1"),
            ("fmt", Some(2), "run-2/check-1"),
            // Without a run, this is the ID of a step of the first one.
            ("check-1", None, "check-1"),
            ("check-1", Some(1), "check-1"),
            ("check-1", Some(2), "run-2/check-1"),
            ("run-2/check-1", None, "run-2/check-1"),
            ("run-2/check-1", Some(2), "run-2/check-1"),
            // A name comes before an ID, but only in the given run.
            ("check-2", None, "check-3"),
            ("check-2", Some(1), "check-3"),
            ("check-2", Some(2), "run-2/check-2"),
        ] {
            let found = chosen(&logs(), step, run);
            assert_eq!(found.as_deref(), Ok(expected), "{step} {run:?}");
        }
    }

    #[test]
    fn the_error_says_which_runs_or_steps_there_are() {
        let steps = "the steps with a log are: setup, agent, fmt (check-1), test (check-2), \
                     check-2 (check-3), fmt (run-2/check-1), lint (run-2/check-2)";
        for (step, run, expected) in [
            ("fmt", Some(0), "no run 0; its runs are: 1, 2, 3"),
            ("fmt", Some(4), "no run 4; its runs are: 1, 2, 3"),
            (
                "agent",
                Some(2),
                "no log of \"agent\" in run 2; the runs with one are: 1",
            ),
            (
                "fmt",
                Some(3),
                "no log of \"fmt\" in run 3; the runs with one are: 1, 2",
            ),
            (
                "run-2/check-1",
                Some(1),
                "no log of \"run-2/check-1\" in run 1; the runs with one are: 2",
            ),
            (
                "nope",
                Some(1),
                &format!("no log of \"nope\" in run 1; {steps}"),
            ),
            ("nope", None, &format!("no log of \"nope\"; {steps}")),
        ] {
            let error = chosen(&logs(), step, run);
            assert_eq!(error, Err(format!("task 7 has {expected}")));
        }
    }

    #[test]
    fn the_error_names_the_last_run_if_only_that_has_the_step() {
        let logs = [log(3, "run-3/check-1", "fmt")];

        for run in [None, Some(1)] {
            let error = chosen(&logs, "check-1", run).expect_err("run 1 has no log");
            assert!(error.ends_with("; the runs with one are: 3"), "{error}");
        }
    }

    #[test]
    fn a_task_without_logs_says_so() {
        for (run, of_run) in [(None, ""), (Some(3), " in run 3")] {
            let error = format!("task 7 has no log of \"fmt\"{of_run}: no step of it has a log");
            assert_eq!(chosen(&[], "fmt", run), Err(error));
        }
    }
}
