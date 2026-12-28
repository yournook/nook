//! Listing the worktrees of a repository also while one of them is made or removed.
//!
//! Git fails then, see [`ProjectLock`]. This is for a command of a person, which cannot wait for
//! the lock: Nook can hold it for minutes, for example during a teardown. An entry is only half
//! made for a moment of that time, so Git is asked again. That also helps if somebody else than
//! Nook makes the worktree, who takes no lock.

use std::path::Path;
use std::time::Duration;

use crate::Error;
use crate::lock::ProjectLock;
use crate::paths::NookDir;
use crate::project::Registry;

/// How often Git is asked again, which takes a second and the time that Git needs.
const TRIES: usize = 20;

/// How long to wait before each of them.
pub(super) const POLL: Duration = Duration::from_millis(50);

/// Whether Nook can be making or removing a worktree of the repository.
pub(super) enum Change<Lock = ProjectLock> {
    /// It is not, as long as this is held.
    Excluded { _lock: Lock },
    /// Somebody else has the lock of the project.
    Possible,
    /// Nobody can tell. The repository is no project on this machine, or its lock cannot be taken.
    Unknown,
}

impl Change {
    /// Creates nothing if the repository with the Git directory `git_dir` is no project of `nook`.
    pub(super) fn look(nook: &NookDir, git_dir: &Path) -> Self {
        // Why Git fails is what the user has to know, and not why this does.
        let Ok(registry) = Registry::load(nook) else {
            return Self::Unknown;
        };
        // Only the paths are compared. To look at the directories of the other projects could take
        // forever, because the disk of one may not answer.
        let mut projects = registry.projects();
        let Some(project) = projects.find(|project| project.git_dir == git_dir) else {
            return Self::Unknown;
        };
        match ProjectLock::try_acquire(&nook.project_lock(&project.name)) {
            Ok(Some(lock)) => Self::Excluded { _lock: lock },
            Ok(None) => Self::Possible,
            Err(_) => Self::Unknown,
        }
    }
}

impl<Lock> Change<Lock> {
    /// The `error` that was found meanwhile, which can be over later if this is
    /// [possible](Self::Possible).
    pub(super) fn explain(&self, error: Error) -> Error {
        match self {
            Self::Possible => Error::WorktreesChange {
                source: Box::new(error),
            },
            Self::Excluded { .. } | Self::Unknown => error,
        }
    }
}

/// What `list` returns once it does not fail. Calls `pause` before each further try.
///
/// # Errors
///
/// Returns the error of the last try, as [`Change::explain`] says it. Only that one is made with
/// what `look` returns, so nothing is locked before.
pub(super) fn list_between_changes<Lock>(
    list: impl Fn() -> Result<Vec<u8>, Error>,
    look: impl Fn() -> Change<Lock>,
    mut pause: impl FnMut(),
) -> Result<Vec<u8>, Error> {
    for _ in 0..TRIES {
        if let Ok(listed) = list() {
            return Ok(listed);
        }
        pause();
    }
    let change = look();
    list().map_err(|error| change.explain(error))
}

#[cfg(test)]
mod tests;
