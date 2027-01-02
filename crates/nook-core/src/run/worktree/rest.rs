//! What Git leaves of a worktree that it has forgotten.
//!
//! Git cannot delete what is in a read-only directory, such as the modules that Go downloads. nook
//! can, but nobody can delete a file with the flag `uchg` of macOS. Nothing would come of failing:
//! the next try would not find the worktree.

use std::future::pending;
use std::path::{Path, PathBuf};
use std::time::Duration;

use tokio::runtime::Handle;

use crate::Error;
use crate::records::store::EventStore;
use crate::repository::project::ProjectName;
use crate::run::git_step::{self, Worked};
use crate::system::delete::Deletion;
use crate::system::error::describe;
use crate::system::paths::NookDir;
use crate::system::supervisor::Supervisor;
use crate::system::task_dir;
use nook_protocol::limit;
use nook_protocol::task::TaskId;

pub(super) const LEFT: &str = "nook could not delete ";

/// The task whose directory for temporary files takes what cannot be deleted, and of which Git is a
/// [step](git_step).
#[derive(Debug, Clone, Copy)]
pub(crate) struct Keeper<'a> {
    pub(crate) nook: &'a NookDir,
    pub(crate) project: &'a ProjectName,
    pub(crate) id: TaskId,
    pub(crate) runs: u32,
    pub(crate) supervisor: &'a Supervisor,
}

impl Keeper<'_> {
    /// Must be called where it may block, with a Tokio runtime.
    pub(super) fn run_git<T: Send + 'static>(
        self,
        store: &mut EventStore,
        limit: Duration,
        over: impl Future<Output = ()>,
        work: impl FnOnce() -> Result<T, Error> + Send + 'static,
    ) -> Result<Worked<T>, Error> {
        let dir = self.nook.merge_dir(self.project, self.id, self.runs);
        let step = (self.id, "worktree");
        let run = git_step::run_in(self.supervisor, store, step, limit, over, dir, |_| work());
        Handle::current().block_on(run)
    }

    /// As [`run_git`](Self::run_git), for work that nobody interrupts. So it cannot hold the
    /// [`ProjectLock`](crate::system::lock::ProjectLock) for ever. `what` says what Git is to do,
    /// such as `remove the worktree /w`.
    pub(super) fn finish_git<T: Send + 'static>(
        self,
        store: &mut EventStore,
        limit: Duration,
        what: &str,
        work: impl FnOnce() -> Result<T, Error> + Send + 'static,
    ) -> Result<T, Error> {
        match self.run_git(store, limit, pending(), work)? {
            Worked::Done(done) => done,
            Worked::TimedOut => Err(Error::other(format!(
                "Git did not {what} in {}, so nook stopped it",
                limit::show(limit)
            ))),
            Worked::GoesOn(error) => {
                let why = format!("could not stop the Git that was to {what}");
                Err(Error::failed(why, error))
            }
        }
    }
}

/// Returns what could not be deleted, for the user. With a `keeper`, `dir` is moved to its
/// directory first. So its path is free for another worktree, and whatever is left is tried again
/// with that directory, also if nook is killed meanwhile.
pub(crate) fn delete(dir: &Path, keeper: Option<Keeper<'_>>) -> Option<String> {
    let moved = keeper.and_then(|keeper| {
        let Keeper {
            nook, project, id, ..
        } = keeper;
        std::fs::symlink_metadata(dir).ok()?;
        let moved = task_dir::take_in(nook, project, id, dir);
        let log =
            |error: &Error| tracing::warn!(error = describe(error), "deleting it where it is");
        moved.inspect_err(log).ok()
    });
    match moved {
        Some(moved) => delete_moved(&moved),
        None => delete_here(dir),
    }
}

pub(super) fn kept(places: &[PathBuf]) -> Option<String> {
    let places: Vec<_> = places.iter().map(|place| place.to_string_lossy()).collect();
    (!places.is_empty()).then(|| {
        format!(
            "{LEFT}{}: it moved this out of the worktree and cannot tell whether you need it, so \
             move what you need to another place, and delete the rest",
            places.join(", ")
        )
    })
}

pub(super) fn delete_moved(moved: &Path) -> Option<String> {
    delete_here(moved).map(|left| format!("{left}; it tries again later"))
}

fn delete_here(dir: &Path) -> Option<String> {
    let mut deletion = Deletion::default();
    deletion.delete(dir);
    deletion.left().map(|left| format!("{LEFT}{left}"))
}

#[cfg(test)]
mod tests;
