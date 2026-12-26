//! `nook task change`: what the user changes about a task that has not started.

use clap::builder::{PossibleValuesParser, TypedValueParser as _};
use clap::{ArgGroup, Args};
use nook_client::text::one_line;
use nook_core::dependency;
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

/// What `task`, which waited to start, does after the change. It is safe to print, although an
/// agent chooses the names of the files in a conflict.
pub(super) fn now(task: &TaskReport) -> String {
    match task.state {
        TaskState::Waiting => {
            let turn = task.turn.as_ref();
            let conflict = turn.and_then(|turn| turn.open_conflict(&task.held_back_by));
            one_line(&conflict.map_or_else(
                || dependency::describe(&task.held_back_by, &task.blocked_by),
                |conflict| format!("waits because {conflict}"),
            ))
        }
        TaskState::Queued => "is queued".to_owned(),
        _ => "started".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use std::time::UNIX_EPOCH;

    use nook_core::event::{Conflicting, StartConflict};
    use nook_core::queue::Turn;

    use super::*;

    #[test]
    fn the_name_of_a_file_in_a_conflict_cannot_change_what_the_terminal_shows() {
        let id = |id| TaskId::new(id).expect("the ID is valid");
        let conflicting = |task| Conflicting {
            task: id(task),
            state: TaskState::Passed,
            commit: None,
        };
        let conflict = StartConflict {
            tasks: vec![conflicting(1), conflicting(2)],
            files: vec!["a\u{1b}[2J\nb".to_owned()],
        };
        let task = TaskReport {
            id: id(3),
            branch: "nook/3".to_owned(),
            state: TaskState::Waiting,
            reason: String::new(),
            waiting_check: None,
            held_back_by: Vec::new(),
            blocked_by: Vec::new(),
            about_earlier: None,
            priority: Priority::Normal,
            turn: Some(Box::new(Turn {
                since: UNIX_EPOCH,
                place: None,
                taken_over: None,
                stuck_behind: Vec::new(),
                conflict: Some(Box::new(conflict)),
                same_files: Vec::new(),
            })),
            activity: None,
            starts: Box::default(),
        };
        assert_eq!(
            now(&task),
            r"waits because the changes of task 1 and task 2 conflict in a\u{1b}[2J b"
        );
    }
}
