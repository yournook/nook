//! `nook task recheck`: run the checks of a task again.

use anyhow::bail;
use clap::builder::TypedValueParser;
use clap::{Args, value_parser};
use nook_client as client;
use nook_client::text::one_line;
use nook_core::limit::{self, GateLimit};
use nook_core::paths::NookDir;
use nook_core::project::Registry;
use nook_core::protocol::{RecheckTask, Request};
use nook_core::task::TaskId;

use crate::current_project;

/// Run the checks of a task again on the commit that was checked.
///
/// The agent does not run again. Nook reads `nook.toml` and
/// `~/.nook/nook.toml` again, except for `[worktree]`, which the worktree
/// was prepared with, so a fixed check command is used and a new `[[gate]]`
/// runs. Every check runs, and the state of the task is decided as for a new
/// task.
///
/// A task whose check has another result than in an earlier run on the same
/// commit, command, and environment needs review and cannot pass without
/// you: running checks until they pass would hide a flaky test. `nook status`
/// shows the signal, and the logs of every run stay.
///
/// Only a task that needs review, failed, or ended in an error is rechecked,
/// and not one that you rejected. It is refused, and nothing changes, if it
/// has no recorded commit, if its branch is gone or points to another commit,
/// if its worktree is gone or has changes, or if no slot is free. A recheck
/// never waits in the queue.
///
/// A gate that reached its limit in the last run can get more time with
/// `--more-time`. Then only the gates that did not finish run again, each with
/// twice its last limit or the one given with `--limit`, and the others keep
/// their results. The limits are for this task only, and `nook.toml` stays as it
/// is. A gate that goes on gets the files of its stopped run in
/// `NOOK_STOPPED_CHECK_DIR`, if the commit, the command and the environment are
/// the same.
///
/// Returns at once. Follow the task with `nook status`.
#[derive(Debug, Args)]
pub struct RecheckArgs {
    /// The ID of the task to check again.
    #[arg(value_parser = value_parser!(u64).try_map(TaskId::try_from))]
    task_id: TaskId,
    /// Run again only the gates that did not finish, with twice their last limit.
    #[arg(long)]
    more_time: bool,
    /// The limit of a gate that did not finish, such as `mutants=90m`, instead of
    /// twice its last one. Implies `--more-time`. Can be given more than once.
    #[arg(long = "limit", value_name = "GATE=LIMIT", value_parser = gate_limit)]
    limits: Vec<GateLimit>,
}

/// Reads `--limit`: the name of a gate, `=`, and a limit such as `90m`.
fn gate_limit(text: &str) -> Result<GateLimit, String> {
    let Some((name, given)) = text.split_once('=') else {
        return Err(format!(
            "expected GATE=LIMIT, such as mutants=90m, not {text:?}"
        ));
    };
    if name.is_empty() {
        return Err(format!("the name of the gate is missing in {text:?}"));
    }
    Ok(GateLimit {
        name: name.to_owned(),
        timeout: limit::parse(given)?,
    })
}

/// Runs the checks of the task `id` of the project of the current directory
/// again and says so, without waiting for them.
///
/// With `more_time`, only the gates that did not finish run again, each with the
/// limit in `limits` or else with twice its last one.
pub fn recheck(args: RecheckArgs) -> anyhow::Result<()> {
    let RecheckArgs {
        task_id: id,
        more_time,
        limits,
    } = args;
    let nook = NookDir::from_home()?;
    let project = current_project(&Registry::load(&nook)?)?.name;
    let mut connection = client::connect(&nook)?;
    let more_time = if more_time || !limits.is_empty() {
        let details = connection.task_details(project.clone(), id)?;
        let given = with_more_time(id, details.did_not_finish(), limits)?;
        Some(given)
    } else {
        None
    };
    connection.request_task(&Request::RecheckTask(RecheckTask {
        project,
        task: id,
        more_time: more_time.clone().unwrap_or_default(),
    }))?;
    match more_time {
        Some(given) => {
            let given: Vec<String> = given
                .iter()
                .map(|gate| format!("{} {}", one_line(&gate.name), limit::show(gate.timeout)))
                .collect();
            println!("rechecking task {id} with more time: {}", given.join(", "));
        }
        None => println!("rechecking task {id}"),
    }
    Ok(())
}

/// The limits that the gates of task `id` get that did not finish: `suggested`, with
/// the ones that the user gave instead.
fn with_more_time(
    id: TaskId,
    suggested: Vec<GateLimit>,
    given: Vec<GateLimit>,
) -> anyhow::Result<Vec<GateLimit>> {
    if suggested.is_empty() {
        bail!("every gate of task {id} finished in the last run, so none gets more time");
    }
    let mut limits = suggested;
    for gate in given {
        let Some(known) = limits.iter_mut().find(|known| known.name == gate.name) else {
            let names: Vec<&str> = limits.iter().map(|known| known.name.as_str()).collect();
            bail!(
                "the gate {:?} of task {id} did not run out of time; these did: {}",
                gate.name,
                names.join(", ")
            );
        };
        known.timeout = gate.timeout;
    }
    Ok(limits)
}
