//! Removing what a task left outside of its worktree, once nothing needs it any more.

use tokio::runtime::Handle;

use super::recorded::RecordedLeft;
use super::stop;
use crate::Error;
use crate::error::describe;
use crate::event::LeftProcess;
use crate::paths::NookDir;
use crate::project::ProjectName;
use crate::store::EventStore;
use crate::task::Task;
use crate::task_dir::{self, Whose};

/// What can still need the temporary files of a task or a trial.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NeededBy {
    Nothing,
    /// A process that was started for it goes on, or may do so.
    Process,
    /// Something that nobody can name, see [`RecordedLeft`]. It has ended when the computer starts
    /// again.
    Unknown,
}

impl NeededBy {
    /// What needs the files while these processes are `going_on`, and with `is_unknown`, maybe
    /// others.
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

/// Stops the processes that `task` left, and returns what can still need its temporary files. If
/// that fails, the log says so.
///
/// Must be called where it may block, with a Tokio runtime.
pub(crate) fn stop_left(
    nook: &NookDir,
    project: &ProjectName,
    store: &EventStore,
    task: &Task,
) -> NeededBy {
    let temporary = nook.task_tmp(project, task.id);
    let stop = || {
        let recorded = RecordedLeft::of_task(store, task.id)?;
        let unknown_in = recorded.unknown_in_this_boot();
        let going_on = stop::stop(task, &temporary, recorded.processes);
        let going_on = Handle::current().block_on(going_on)?;
        Ok(NeededBy::from(&going_on, unknown_in?.is_some()))
    };
    stop().unwrap_or_else(|error: Error| {
        tracing::warn!(
            error = describe(&error),
            "a task that ends left something running"
        );
        NeededBy::Process
    })
}

/// Removes the directory for the temporary files of a task or a trial, unless it is `needed_by`
/// something. A server that everything of the user shares, such as that of sccache, has the
/// directory as its `TMPDIR`, and without it, every later build through that server would fail.
/// The mark stays with the files, so that they can be removed later.
///
/// The log says what was removed, and how much space came free.
pub(crate) fn remove_temporary(
    nook: &NookDir,
    project: &ProjectName,
    whose: Whose,
    needed_by: NeededBy,
) {
    match needed_by {
        NeededBy::Nothing => {}
        NeededBy::Process => {
            tracing::info!(
                %project,
                %whose,
                "kept the temporary files, because a process that was started for them may go on \
                 and need them"
            );
            return;
        }
        NeededBy::Unknown => {
            tracing::info!(
                %project,
                %whose,
                "kept the temporary files until the computer starts again, because nobody knows \
                 what still needs them"
            );
            return;
        }
    }
    let Some(removed) = task_dir::remove(nook, project, whose) else {
        tracing::warn!(%project, %whose, "kept the temporary files, because they lack the mark");
        return;
    };
    if removed.removed > 0 {
        tracing::info!(
            %project,
            %whose,
            files = removed.removed,
            freed = megabytes(removed.freed),
            "removed the temporary files"
        );
    }
    if let Some(left) = removed.left() {
        tracing::warn!(%project, %whose, left, "could not remove all temporary files");
    }
}

/// `bytes` for a person, such as `5.2 MB`.
fn megabytes(bytes: u64) -> String {
    let tenths = bytes.div_ceil(100_000);
    format!("{}.{} MB", tenths / 10, tenths % 10)
}

#[cfg(test)]
mod tests {
    use nook_test_support::TempHome;

    use super::*;
    use crate::logging::logged;

    #[test]
    fn the_log_says_what_was_removed_and_nothing_if_nothing_was_there() {
        let home = TempHome::new();
        let nook = NookDir::new(home.nook_dir());
        let project = "app".parse().unwrap();
        let nothing = NeededBy::Nothing;
        let remove = || logged(|| remove_temporary(&nook, &project, Whose::Trial, nothing)).1;
        assert_eq!(remove(), "");

        task_dir::create(&nook, &project, Whose::Trial).unwrap();
        let log = remove();
        assert!(log.contains("removed the temporary files"), "{log}");
    }

    /// Nook also keeps them if it failed to find out whether a process goes on.
    #[test]
    fn the_log_does_not_claim_that_a_process_goes_on() {
        let home = TempHome::new();
        let nook = NookDir::new(home.nook_dir());
        let project = "app".parse().unwrap();
        let directory = task_dir::create(&nook, &project, Whose::Trial).unwrap();

        let remove = || remove_temporary(&nook, &project, Whose::Trial, NeededBy::Process);
        let ((), log) = logged(remove);

        assert!(directory.exists());
        let why = "a process that was started for them may go on and need them";
        assert!(log.contains(why), "{log}");
    }

    #[test]
    fn the_space_is_shown_in_megabytes_and_a_little_is_not_nothing() {
        for (bytes, shown) in [
            (0, "0.0 MB"),
            (1, "0.1 MB"),
            (100_000, "0.1 MB"),
            (5_200_000, "5.2 MB"),
            (134_000_001, "134.1 MB"),
        ] {
            assert_eq!(megabytes(bytes), shown);
        }
    }
}
