//! `nook task change`: what the user changes about a task that has not started.

use clap::builder::{PossibleValuesParser, TypedValueParser as _};
use clap::{ArgGroup, Args};
use nook_core::dependency;
use nook_core::hold::{self, Hold};
use nook_core::protocol::Request;
use nook_core::queue::{Priority, Reschedule};
use nook_core::status::TaskReport;
use nook_core::task::{TaskId, TaskState};

use crate::Here;

/// Change when a task starts that is waiting or queued, and with which agent.
///
/// Sets its priority or its agent, and adds or takes away tasks that it waits for. A task
/// that waits for nothing anymore starts at once, or is queued if no slot is free. It keeps
/// its place among the tasks with the same priority.
///
/// If a task was dropped or cleaned, those that wait for it need you: take the
/// dependency away with `--not-after`, or drop them too. `nook task behind` does either for
/// all of them at once. Nook does neither by itself.
///
/// It is refused, and nothing changes, if the task has started, if tasks would wait for
/// each other in a circle, or if no agent has the name.
#[derive(Debug, Args)]
#[command(group = ArgGroup::new("change").required(true).multiple(true)
    .args(["priority", "after", "not_after", "agent"]))]
pub struct ChangeArgs {
    /// The ID of the task to change.
    task_id: TaskId,
    /// Its new priority. `nook run --help` says what it does.
    #[arg(long, value_parser = priority_parser())]
    priority: Option<Priority>,
    /// Start it only after the task with this ID is done too. Repeat it for more.
    #[arg(long, value_name = "TASK_ID")]
    after: Vec<TaskId>,
    /// Do not wait for the task with this ID anymore. Repeat it for more.
    #[arg(long, value_name = "TASK_ID")]
    not_after: Vec<TaskId>,
    /// Start it with the [[agent]] of this name. `agent` under [github.issues] in nook.toml
    /// names the one for new tasks from issues with the label.
    #[arg(long, value_name = "NAME")]
    agent: Option<String>,
}

/// Reads a priority, and lists them all in the help and for a wrong one.
pub fn priority_parser() -> impl clap::builder::TypedValueParser<Value = Priority> {
    PossibleValuesParser::new(Priority::NAMES).try_map(|name| name.parse::<Priority>())
}

/// Changes the task and says where it is now.
pub fn change(here: &mut Here, args: ChangeArgs) -> anyhow::Result<()> {
    let ChangeArgs {
        task_id: id,
        priority,
        after,
        not_after,
        agent,
    } = args;
    let task = here.connection.request_task(&Request::ChangeTask {
        project: here.name(),
        task: id,
        change: Reschedule {
            priority,
            after,
            not_after,
            agent,
        },
    })?;
    println!("changed task {id}, which {}", now(&task));
    Ok(())
}

/// Nook could not drop the task by a rule, so it never starts by itself.
const REFUSED: Hold = Hold::ClosedPullRequest { is_refused: true };

/// What `task`, which waited to start, does after the change.
pub(super) fn now(task: &TaskReport) -> String {
    match (task.state, hold::by_closing(&task.reason)) {
        (_, Some(REFUSED)) => format!("waits because {REFUSED}"),
        (TaskState::Waiting, closed) => {
            let turn = task.turn.as_ref();
            let conflict = turn.and_then(|turn| turn.open_conflict(&task.held_back_by));
            let waits = conflict.map_or_else(
                || dependency::describe(&task.held_back_by, &task.blocked_by),
                |conflict| format!("waits because {conflict}"),
            );
            match closed {
                Some(hold) => format!("{waits}; {hold}"),
                None => waits,
            }
        }
        (_, Some(hold)) => format!("waits because {hold}"),
        (TaskState::Queued, None) => "is queued".to_owned(),
        _ => "started".to_owned(),
    }
}

#[cfg(test)]
mod tests;
