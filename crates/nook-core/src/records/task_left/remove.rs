use nook_protocol::event::LeftProcess;
use tokio::runtime::Handle;

use super::recorded::RecordedLeft;
use crate::Error;
use crate::records::store::EventStore;
use crate::records::task::{Task, TaskId};
use crate::repository::project::ProjectName;
use crate::system::error::describe;
use crate::system::left::stop;
use crate::system::paths::NookDir;
use crate::system::room::size;
use crate::system::task_dir;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NeededBy {
    Nothing,
    /// A process of the task goes on, or may do so.
    Process,
    /// Something that nobody can name, see [`RecordedLeft`]. A start of the computer ends it.
    Unknown,
}

impl NeededBy {
    pub(crate) fn from(going_on: &[LeftProcess], is_unknown: bool) -> Self {
        if is_unknown {
            Self::Unknown
        } else if going_on.is_empty() {
            Self::Nothing
        } else {
            Self::Process
        }
    }
}

/// Returns what can still need the temporary files of `task`. Must be called where it may block,
/// with a Tokio runtime.
pub(crate) fn stop_left(
    nook: &NookDir,
    project: &ProjectName,
    store: &EventStore,
    task: &Task,
) -> NeededBy {
    let temporary = nook.task_tmp(project, task.id);
    let stop = || {
        let recorded = RecordedLeft::of_task(store, task.id)?;
        let is_unknown = recorded.has_unknown_in_this_boot();
        let going_on = stop::stop(task, &temporary, recorded.processes);
        let going_on = Handle::current().block_on(going_on)?;
        Ok(NeededBy::from(&going_on, is_unknown?))
    };
    stop().unwrap_or_else(|error: Error| {
        tracing::warn!(
            error = describe(&error),
            "a task that ends left something running"
        );
        NeededBy::Process
    })
}

/// Removes nothing if the directory is `needed_by` something. A server that everything of the user
/// shares, such as that of sccache, has it as its `TMPDIR`, and without it, every later build
/// through that server would fail. The mark stays with the files, so that they can be removed
/// later.
pub(crate) fn remove_temporary(
    nook: &NookDir,
    project: &ProjectName,
    id: TaskId,
    needed_by: NeededBy,
) {
    match needed_by {
        NeededBy::Nothing => {}
        NeededBy::Process => {
            tracing::info!(
                %project,
                task = %id,
                "kept the temporary files, because a process that was started for them may go on \
                 and need them"
            );
            return;
        }
        NeededBy::Unknown => {
            tracing::info!(
                %project,
                task = %id,
                "kept the temporary files until the computer starts again, because nobody knows \
                 what still needs them"
            );
            return;
        }
    }
    let Some(removed) = task_dir::remove(nook, project, id) else {
        tracing::warn!(%project, task = %id, "kept the temporary files, because they lack the mark");
        return;
    };
    if removed.removed > 0 {
        tracing::info!(
            %project,
            task = %id,
            files = removed.removed,
            freed = size::show(removed.freed),
            "removed the temporary files"
        );
    }
    if let Some(left) = removed.left() {
        tracing::warn!(%project, task = %id, left, "could not remove all temporary files");
    }
}

#[cfg(test)]
mod tests;
