//! Making the worktree of a task without holding up the project.
//!
//! `git worktree add` first makes the branch and an entry in the repository, which takes moments, and
//! then writes the files. That can take long or hang, because of a filter such as Git LFS, a hook, or a
//! network disk. Only the first part needs the [`ProjectLock`], so Nook lets Git do the two one after
//! the other, as one [step](crate::run::git_step) of the task.
//!
//! Until all files are there, the worktree is locked, as Git itself does it. So whoever finds it later
//! knows that it is only half made.

use std::cell::Cell;
use std::fs;
use std::future::pending;
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use nook_protocol::limit;
use tokio::time::sleep;

use super::clean::{branch_commit, delete_branch, is_listed, is_locked};
use super::rest::{self, Keeper};
use super::{LOCKED_LIMIT, away, register};
use crate::Error;
use crate::records::store::EventStore;
use crate::records::task::Task;
use crate::repository::git::{Git, Hooks, git};
use crate::run::git_step::Worked;
use crate::run::interruption::Interruption;
use crate::system::error::describe;
use crate::system::lock::ProjectLock;

/// How long Git may write the files. Only the task itself waits for that, and a download of Git LFS can
/// take long. What it has downloaded is there for the next try.
pub(super) const FILES_LIMIT: Duration = Duration::from_hours(1);

/// What makes the worktree of a task.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Making<'a> {
    /// The lock file of the project.
    pub(crate) lock: &'a Path,
    /// Any path inside the repository.
    pub(crate) repo: &'a Path,
    pub(crate) task: &'a Task,
    pub(crate) keeper: Keeper<'a>,
    /// A stop of the task ends Git.
    pub(crate) interruption: &'a Interruption,
}

/// The locks under which a worktree is made, until somebody lets go of them.
type Locks = Mutex<Option<(ProjectLock, ProjectLock)>>;

fn held(locks: &Locks) -> MutexGuard<'_, Option<(ProjectLock, ProjectLock)>> {
    locks.lock().unwrap_or_else(PoisonError::into_inner)
}

/// How a step failed.
enum Failed {
    /// Git ended by itself, and said why.
    Ended(Error),
    /// It was stopped, for this reason.
    CutOff(Error),
    /// It may go on, or the daemon stops. The next run looks at what is there.
    Open(Error),
}

impl Making<'_> {
    /// Makes the worktree at `commit`, together with the branch of the task if that `is_new`, and lets
    /// go of `locks` before the files are written. If this fails, it removes what there is, unless
    /// nobody can do that now: then the next run [does](super::super::start::unrecorded::complete).
    ///
    /// Must be called where it may block, with a Tokio runtime.
    ///
    /// # Errors
    ///
    /// Fails if git fails or takes too long, and if the user stops the task.
    pub(crate) fn make(
        &self,
        store: &mut EventStore,
        locks: (ProjectLock, ProjectLock),
        commit: &str,
        is_new: bool,
    ) -> Result<(), Error> {
        // Whoever takes them first lets go of them: the step, or this if the step got stuck.
        let locks = Arc::new(Mutex::new(Some(locks)));
        let work = {
            let (repo, task, commit) = (self.repo.to_owned(), self.task.clone(), commit.to_owned());
            let locks = Arc::clone(&locks);
            move || {
                register(&repo, &task, is_new.then_some(&*commit))?;
                drop(held(&locks).take());
                fill(&task.worktree, &commit)
            }
        };
        let is_late = Cell::new(false);
        let late = async {
            sleep(LOCKED_LIMIT).await;
            if held(&locks).is_none() {
                pending::<()>().await;
            }
            is_late.set(true);
        };
        let over = async {
            tokio::select! {
                () = self.interruption.requested() => {}
                () = late => {}
            }
        };
        let made = self.keeper.run_git(store, FILES_LIMIT, over, work);
        let left = held(&locks).take();
        let Err(failed) = self.failure(made, is_late.get()) else {
            return Ok(());
        };
        // Whoever else changes the repository must not meet what is half made.
        let _lock = match left {
            Some((shared, turn)) => (shared, Some(turn)),
            None => (ProjectLock::acquire(self.lock)?, None),
        };
        Err(self.undo_after(failed, is_new.then_some(commit)))
    }

    /// Says how the step failed that `made` the worktree. `is_late` is whether it was stopped because it
    /// held the lock for too long.
    fn failure(&self, made: Result<Worked<()>, Error>, is_late: bool) -> Result<(), Failed> {
        let too_long = |limit| {
            Err(Failed::CutOff(Error::other(format!(
                "Git did not make the worktree in {}, so Nook stopped it; a filter such as Git LFS, a \
                 hook of the repository, or the disk may hang; once git worktree add works by hand, \
                 retry the task",
                limit::show(limit)
            ))))
        };
        let error = match made {
            Ok(Worked::Done(Ok(()))) => return Ok(()),
            _ if self.keeper.supervisor.is_stopping() => {
                return Err(Failed::Open(Error::daemon_stopping()));
            }
            Ok(Worked::GoesOn(error)) => {
                let why = "could not stop Git, which makes the worktree";
                return Err(Failed::Open(Error::failed(why, error)));
            }
            Ok(Worked::TimedOut) => return too_long(FILES_LIMIT),
            Ok(Worked::Done(Err(_))) if is_late => return too_long(LOCKED_LIMIT),
            Ok(Worked::Done(Err(_))) if self.interruption.is_requested() => {
                let step = "making the worktree".to_owned();
                return Err(Failed::CutOff(Error::Interrupted { step }));
            }
            Ok(Worked::Done(Err(error))) | Err(error) => error,
        };
        Err(Failed::Ended(error))
    }

    /// Removes what a step left that `failed`. The caller holds the [`ProjectLock`]. Returns why there
    /// is no worktree, and what a person has to do if something is left.
    fn undo_after(&self, failed: Failed, new: Option<&str>) -> Error {
        let Self { repo, task, .. } = *self;
        let error = match failed {
            Failed::Open(error) => return error,
            // A hook that fails leaves a whole worktree, which the next run takes.
            Failed::Ended(error) if !is_locked(repo, &task.worktree).unwrap_or(true) => {
                return error;
            }
            Failed::Ended(error) | Failed::CutOff(error) => error,
        };
        let undone = undo(repo, task, self.keeper).and_then(|()| {
            // Not if somebody made a commit on it.
            let is_unused = new.is_some() && branch_commit(repo, &task.branch)?.as_deref() == new;
            new.filter(|_| is_unused)
                .map_or(Ok(()), |commit| delete_branch(repo, &task.branch, commit))
        });
        match undone {
            Ok(()) => error,
            Err(why) => error.reworded(format!(
                "{}; what Git had made is still there: {}",
                describe(&error),
                describe(&why)
            )),
        }
    }
}

/// Removes the half-made worktree of `task`, in which nobody has worked. The caller holds the
/// [`ProjectLock`], and no git makes it anymore.
pub(crate) fn undo(repo: &Path, task: &Task, keeper: Keeper<'_>) -> Result<(), Error> {
    let left = if is_listed(repo, &task.worktree)? {
        // Twice, because it is locked.
        away::remove(repo, &task.worktree, keeper, &["--force", "--force"])?
    } else {
        rest::delete(&task.worktree, Some(keeper))
    };
    left.map_or(Ok(()), |left| Err(Error::other(left)))
}

/// Does in the new `worktree` at `commit` what `git worktree add` does after it has made the entry.
pub(super) fn fill(worktree: &Path, commit: &str) -> Result<(), Error> {
    let git_with_hooks = || Git::new(Hooks::On, None, worktree);
    let reset = ["reset", "--hard", "--no-recurse-submodules", "--quiet"];
    git_with_hooks().args(reset).run()?;
    let lock = [
        "rev-parse",
        "--path-format=absolute",
        "--git-path",
        "locked",
    ];
    let lock = git(worktree, lock).path()?;
    fs::remove_file(&lock)
        .map_err(|error| Error::failed(format!("could not delete {}", lock.display()), error))?;
    // There is no commit before it.
    let none = "0".repeat(commit.len());
    let hook = ["hook", "run", "--ignore-missing", "post-checkout", "--"];
    git_with_hooks().args(hook).args([&none, commit, "1"]).run()
}
