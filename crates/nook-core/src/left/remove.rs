//! Removing what a task left outside of its worktree, once nothing needs it any more.

use tokio::runtime::Handle;

use super::stop;
use crate::error::describe;
use crate::paths::NookDir;
use crate::project::ProjectName;
use crate::store::EventStore;
use crate::task::Task;
use crate::task_dir::{self, Whose};

/// Stops the processes that `task` left, and returns whether nothing of it runs any more. If
/// that fails, the log says so.
///
/// Must be called where it may block, with a Tokio runtime.
pub(crate) fn stop_left(
    nook: &NookDir,
    project: &ProjectName,
    store: &EventStore,
    task: &Task,
) -> bool {
    let temporary = nook.task_tmp(project, task.id);
    match Handle::current().block_on(stop::stop(store, task, &temporary)) {
        Ok(going_on) => going_on.is_empty(),
        Err(error) => {
            tracing::warn!(
                error = describe(&error),
                "a task that ends left something running"
            );
            false
        }
    }
}

/// Removes the directory for the temporary files of a task or a trial, unless a process of it goes
/// on, or may do so, for which `nothing_runs` is false. A server that everything of the user
/// shares, such as that of sccache, has the directory as its `TMPDIR`, and without it, every later
/// build through that server would fail. The mark stays with the files, so that they can be
/// removed later.
///
/// The log says what was removed, and how much space came free.
pub(crate) fn remove_temporary(
    nook: &NookDir,
    project: &ProjectName,
    whose: Whose,
    nothing_runs: bool,
) {
    if !nothing_runs {
        tracing::info!(
            %project,
            %whose,
            "kept the temporary files, because a process that was started for them goes on and may \
             need them"
        );
        return;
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
        let remove = || logged(|| remove_temporary(&nook, &project, Whose::Trial, true)).1;
        assert_eq!(remove(), "");

        task_dir::create(&nook, &project, Whose::Trial).unwrap();
        let log = remove();
        assert!(log.contains("removed the temporary files"), "{log}");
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
