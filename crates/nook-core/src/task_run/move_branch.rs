//! Moving the branch and the worktree of a task to a merge that Nook has made.
//!
//! The [`Update`] is recorded before that. Git runs in the process group of a [step](git_step), so
//! if the daemon is killed, the next one stops it before it looks at the worktree.
//!
//! Nobody asked for a merge with the base branch, so it must not end in the middle. It is made only
//! if Git has just [plain files](super::plain) to write then, which takes moments. A stop of the
//! task and the end of the daemon wait for that. An update with the changes of earlier tasks can run
//! a filter that downloads files, such as Git LFS. Somebody asked for it, and can stop it.
//!
//! What is left if Git ended in the middle is for a person to decide, see
//! [`TaskGit::finish_move`].

use std::future::pending;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use tokio::task::spawn_blocking;

use super::TaskRun;
use crate::Error;
use crate::during::git_step::{self, Worked};
use crate::earlier::event::Update;
use crate::error::describe;
use crate::prepared::made::LeftOut;
use crate::private;
use crate::store::EventStore;
use crate::task::Task;
use crate::task_git::{TaskGit, remove_dir};

/// How long the move to a merge with the base branch may take, and how long Git may read the files of
/// the worktree before it. The move takes moments. This is for a disk that hangs.
pub(crate) const LIMIT: Duration = Duration::from_mins(10);

/// How long Git may read the files of the worktree after a move that did not come to its end. Somebody
/// who stopped the task can wait for that, and whoever opens the worktree next looks again.
pub(crate) const LOOK_LIMIT: Duration = Duration::from_mins(1);

/// Where the branch is after an attempt to move it.
#[derive(Debug)]
pub(super) enum Moved {
    ToMerge,
    /// It stayed at the commit of the task for this reason, and so did the files.
    No(Error),
}

impl TaskRun<'_> {
    /// Does `work` with Git as a step of the active `task`, as [`git_step::run`] does. It gets a
    /// private directory, which is deleted after it.
    pub(super) async fn run_git<T: Send + 'static>(
        &self,
        store: &mut EventStore,
        task: &Task,
        limit: Duration,
        over: impl Future<Output = ()>,
        work: impl FnOnce(&Path) -> Result<T, Error> + Send + 'static,
    ) -> Result<Worked<T>, Error> {
        // Beside that of the gates, and deleted like that if a daemon leaves it.
        let dir = self.nook.during(self.project, task.id, task.runs);
        let dir = dir.with_extension("merge");
        let work = {
            let dir = dir.clone();
            move || with_dir(&dir, work)
        };
        let step = (task.id, "merge", None);
        git_step::run(self.supervisor, store, step, limit, over, dir, work).await
    }

    /// Moves the branch of `task` and its worktree, that of `git`, to the merge of the recorded
    /// `update`.
    ///
    /// Nobody asked for one with the base branch. So the branch stays where it is if anything differs
    /// from the commit of the task, or if an ignored file is in the way.
    ///
    /// # Errors
    ///
    /// Fails if a process of Git could not be stopped, and as [`TaskGit::finish_move`] does.
    pub(super) async fn move_branch(
        &self,
        store: &mut EventStore,
        task: &Task,
        git: &Arc<TaskGit>,
        (update, left_out): (&Update, &LeftOut),
    ) -> Result<Moved, Error> {
        let work = {
            let (git, merged) = (git.clone(), update.merged.clone());
            let is_of_base = update.base.is_some();
            move |_: &Path| {
                if is_of_base {
                    git.move_beside_ignored(&merged)
                } else {
                    git.move_to(&merged)
                }
            }
        };
        let moved = if update.base.is_some() {
            // This reads every file, which can run filters. So it can be cut off, and the move finds
            // in the index what this has read.
            let is_same = {
                let (git, branch) = (git.clone(), task.branch.clone());
                let (commit, left_out) = (update.commit.clone(), left_out.clone());
                move |_: &Path| {
                    git.ensure_on_branch(&branch)?;
                    git.ensure_matches(&commit, &left_out)
                }
            };
            let is_same = self.run_git(store, task, LIMIT, self.interruption(), is_same);
            match is_same.await {
                Ok(Worked::Done(Ok(()))) => {}
                Ok(Worked::GoesOn(error)) => return Err(goes_on(error)),
                // Also if the daemon is stopping. The checks do not start then and say so.
                Ok(Worked::Done(Err(why))) | Err(why) => return Ok(Moved::No(why)),
                Ok(Worked::TimedOut) => {
                    let why = "Git did not read the files of the worktree in time";
                    return Ok(Moved::No(Error::other(why)));
                }
            }
            let _until_it_is_over = self.supervisor.not_cut_off().await;
            self.run_git(store, task, LIMIT, pending(), work).await
        } else {
            let over = self.interruption();
            self.run_git(store, task, Duration::MAX, over, work).await
        };
        let why = match moved {
            Ok(Worked::Done(Ok(()))) => return Ok(Moved::ToMerge),
            Ok(Worked::GoesOn(error)) => return Err(goes_on(error)),
            Ok(Worked::TimedOut) => {
                Error::other("Git did not write the files of the merge in time")
            }
            Ok(Worked::Done(Err(error))) | Err(error) => error,
        };
        if self.supervisor.is_stopping() {
            // The next run looks at what is there.
            return Err(Error::daemon_stopping());
        }
        match self.has_moved(store, task, git, &update.merged).await {
            Ok(true) => Ok(Moved::ToMerge),
            Ok(false) => Ok(Moved::No(why)),
            Err(_) if self.supervisor.is_stopping() => Err(Error::daemon_stopping()),
            // What a person can do comes first.
            Err(error) => Err(error.reworded(format!(
                "{}\nThe merge was interrupted because of this: {}",
                describe(&error),
                describe(&why)
            ))),
        }
    }

    /// Whether the branch of `task` has the commit `merged` after a move that failed.
    ///
    /// # Errors
    ///
    /// Fails as [`TaskGit::finish_move`] does, and if Git cannot read the files in time. Whoever opens
    /// the worktree next looks again then.
    async fn has_moved(
        &self,
        store: &mut EventStore,
        task: &Task,
        git: &Arc<TaskGit>,
        merged: &str,
    ) -> Result<bool, Error> {
        let is_moving = {
            let git = git.clone();
            spawn_blocking(move || git.is_moving())
        };
        // If not, Git has not begun, or has refused the move, and no file has to be read.
        if is_moving.await.expect("reading a note does not panic")? {
            let look = {
                let git = git.clone();
                move |_: &Path| git.finish_move()
            };
            // It can run filters. A stop of the task does not end it, because that can be why the move
            // failed.
            let looked = self.run_git(store, task, LOOK_LIMIT, pending(), look);
            match looked.await? {
                Worked::Done(looked) => looked?,
                Worked::TimedOut => {
                    return Err(Error::other(
                        "a merge was interrupted, and Git could not read the files of the worktree in \
                         time to say whether files of the merge are left; the next run looks again",
                    ));
                }
                Worked::GoesOn(error) => return Err(goes_on(error)),
            }
        }
        is_at(git, merged.to_owned()).await
    }
}

/// Whether `commit` is checked out in the worktree of `git`.
pub(super) async fn is_at(git: &Arc<TaskGit>, commit: String) -> Result<bool, Error> {
    let git = git.clone();
    let head = spawn_blocking(move || git.head());
    let head = head.await.expect("reading a commit does not panic")?;
    Ok(head == commit)
}

/// Does `work` while there is the private directory `dir`.
fn with_dir<T>(dir: &Path, work: impl FnOnce(&Path) -> Result<T, Error>) -> Result<T, Error> {
    remove_dir(dir)?;
    private::create_dir(dir)
        .map_err(|error| Error::failed(format!("could not create {}", dir.display()), error))?;
    let worked = work(dir);
    if let Err(error) = remove_dir(dir) {
        tracing::warn!(%error, "could not delete the files of a merge that nobody needs anymore");
    }
    worked
}

pub(super) fn goes_on(error: Error) -> Error {
    Error::failed("could not stop Git, which merges for the task", error)
}
