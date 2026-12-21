use std::path::PathBuf;
use std::process::ExitStatus;
use std::time::Duration;

use crate::error::describe_exit;

/// An error about what nook puts in a new worktree, and about `worktree.setup`.
#[derive(Debug, thiserror::Error)]
pub enum PrepareError {
    /// A file listed in `worktree.copy` is not in the original repository.
    #[error(
        "{} is listed in worktree.copy of nook.toml or ~/.nook/nook.toml but is missing \
         from the repository",
        path.display()
    )]
    CopyFileMissing { path: PathBuf },
    /// A directory listed in `worktree.shared` is not in the original
    /// repository.
    #[error(
        "{} is listed in worktree.shared of nook.toml or ~/.nook/nook.toml but is not a \
         directory in the repository",
        path.display()
    )]
    SharedDirMissing { path: PathBuf },
    /// A file could not be copied or a link could not be made in the task's
    /// worktree.
    #[error("could not prepare {} in the worktree", path.display())]
    PrepareWorktree {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    /// A file or link that nook put in the task's worktree could not be
    /// removed, so the worktree was not removed either.
    #[error("could not remove {}, so the worktree was not removed", path.display())]
    RemovePrepared {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    /// `worktree.setup` exited without success.
    #[error("setup {}", describe_exit(*.status))]
    SetupFailed { status: ExitStatus },
    /// The `worktree.setup` command ran longer than its timeout.
    #[error("setup timed out after {timeout:?}")]
    SetupTimedOut { timeout: Duration },
}
