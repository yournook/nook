//! Moving the branch and the worktree of a task to a merge that Nook has made.
//!
//! Git writes the files then, and can run a filter that downloads them, such as Git LFS. So it runs in
//! the process group of a [step](git_step), which a stop of the task and the end of the daemon cut
//! off. If the daemon is killed, the next one stops the group before it looks at the worktree.
//!
//! The [`Update`] is recorded before that. Whatever ends the move, the worktree is at the commit of
//! the task or at the merge after it: what Git has written for a merge that the branch did not get is
//! put back. A [note](crate::task_git) in the worktree says so until that is done. The next daemon
//! [tries it](put_back_left) before it answers its first client, for which it has little time. Each
//! run does it before anything else, and ends if it cannot, so no run takes them for its own work.

use std::future::pending;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use tokio::task::spawn_blocking;
use tokio::time::Instant;

use super::TaskRun;
use crate::Error;
use crate::during::git_step::{self, Worked};
use crate::earlier::event::Update;
use crate::error::describe;
use crate::paths::NookDir;
use crate::prepared::made::LeftOut;
use crate::private;
use crate::project::ProjectName;
use crate::store::EventStore;
use crate::supervisor::Supervisor;
use crate::task::{Task, TaskState};
use crate::task_git::{TaskGit, remove_dir};

/// How long Git may take to put the files back. Those are files that the worktree had a moment ago.
const TO_PUT_BACK: Duration = Duration::from_secs(30);

/// Where the branch is after an attempt to move it.
#[derive(Debug)]
pub(super) enum Moved {
    ToMerge,
    /// It stayed at the commit of the task for this reason, and so did the files.
    No(Error),
}

/// What Git runs with as a step of a task of `project`.
#[derive(Debug, Clone, Copy)]
pub(crate) struct GitSteps<'a> {
    pub(crate) supervisor: &'a Supervisor,
    pub(crate) nook: &'a NookDir,
    pub(crate) project: &'a ProjectName,
}

impl GitSteps<'_> {
    /// Puts the files back that Git had written for a merge that the branch of `task` did not get, if
    /// there can be any. `git_dir` is that of the repository. No Git of the move may run anymore.
    async fn put_back(
        self,
        store: &mut EventStore,
        (task, git_dir): (&Task, &Path),
        limit: Duration,
    ) -> Result<Worked<()>, Error> {
        let open = {
            let index = self.nook.task_index(self.project, task.id);
            let (id, git_dir, worktree) = (task.id, git_dir.to_owned(), task.worktree.clone());
            move || TaskGit::reopen_as_it_is(id, &git_dir, &worktree, index)
        };
        let is_half = open.clone();
        let is_half = spawn_blocking(move || is_half()?.is_half_moved());
        if !is_half.await.expect("reading a file does not panic")? {
            return Ok(Worked::Done(Ok(())));
        }
        let history = store.history(task.id)?;
        let placed = history.placed.as_ref();
        let left_out = { history.worktree() }.map_or_default(|config| LeftOut::new(config, placed));
        let work = move || open()?.put_back(&left_out);
        self.run(store, task, limit, pending(), work).await
    }

    /// Does `work` with Git as a step of the active `task`, as [`git_step::run`] does.
    pub(crate) async fn run<T: Send + 'static>(
        self,
        store: &mut EventStore,
        task: &Task,
        limit: Duration,
        over: impl Future<Output = ()>,
        work: impl FnOnce() -> Result<T, Error> + Send + 'static,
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
}

impl TaskRun<'_> {
    pub(super) fn git_steps(&self) -> GitSteps<'_> {
        GitSteps {
            supervisor: self.supervisor,
            nook: self.nook,
            project: self.project,
        }
    }

    /// Moves the branch of `task` and its worktree, that of `git`, to the merge of the recorded
    /// `update`, until `limit` has passed or the user stops the task.
    ///
    /// Nobody asked for one with the base branch. So the branch stays where it is if anything differs
    /// from the commit of the task, or if an ignored file is in the way.
    ///
    /// # Errors
    ///
    /// Fails if a process of Git could not be stopped, if the files could not be put back, or if the
    /// branch moved without the index of the worktree.
    pub(super) async fn move_branch(
        &self,
        store: &mut EventStore,
        task: &Task,
        git: &Arc<TaskGit>,
        (update, left_out): (&Update, &LeftOut),
        limit: Duration,
    ) -> Result<Moved, Error> {
        let work = {
            let (git, branch) = (git.clone(), task.branch.clone());
            let (update, left_out) = (update.clone(), left_out.clone());
            move || {
                if update.base.is_none() {
                    return git.move_to(&update.merged).map(Ok);
                }
                let is_same = git.ensure_on_branch(&branch);
                let is_same = is_same.and_then(|()| git.ensure_matches(&update.commit, &left_out));
                if is_same.is_err() {
                    return Ok(is_same);
                }
                git.move_beside_ignored(&update.merged).map(Ok)
            }
        };
        let moved = { self.git_steps() }.run(store, task, limit, self.interruption(), work);
        let why = match moved.await {
            Ok(Worked::Done(Ok(Ok(())))) => return Ok(Moved::ToMerge),
            // Git has written nothing.
            Ok(Worked::Done(Ok(Err(differs)))) => return Ok(Moved::No(differs)),
            Ok(Worked::GoesOn(error)) => return Err(goes_on(error)),
            Ok(Worked::TimedOut) => {
                Error::other("Git did not write the files of the merge in time")
            }
            Ok(Worked::Done(Err(error))) | Err(error) => error,
        };
        let has_moved = self.look_after(store, task, git, (update, left_out));
        Ok(if has_moved.await? {
            Moved::ToMerge
        } else {
            Moved::No(why)
        })
    }

    /// Puts the files back that an earlier run or daemon left of a merge, before the run of `task`
    /// does anything in its worktree.
    ///
    /// # Errors
    ///
    /// Fails if that is not possible. The next run would take them for the work of the task.
    pub(super) async fn put_files_back(
        &self,
        store: &mut EventStore,
        task: &Task,
    ) -> Result<(), Error> {
        let of = (task, &*self.git_dir);
        done(
            { self.git_steps() }
                .put_back(store, of, TO_PUT_BACK)
                .await?,
        )
    }

    /// Whether the branch has the merge after a move that did not come to its end. If not, the files
    /// are put back. The user can have stopped the task, and waits for this.
    async fn look_after(
        &self,
        store: &mut EventStore,
        task: &Task,
        git: &Arc<TaskGit>,
        (update, left_out): (&Update, &LeftOut),
    ) -> Result<bool, Error> {
        if self.supervisor.is_stopping() {
            // No step can run anymore, and a Git without one would go on beside the next daemon. The
            // next run puts the files back. The checks would only say that these do not match.
            let has_moved = is_at(git, update.merged.clone()).await?;
            return has_moved.then_some(true).ok_or_else(Error::daemon_stopping);
        }
        let look = {
            let (git, merged) = (git.clone(), update.merged.clone());
            let left_out = left_out.clone();
            move || {
                git.finish_move()?;
                git.put_back(&left_out)?;
                Ok(git.head()? == merged)
            }
        };
        let looked = { self.git_steps() }.run(store, task, TO_PUT_BACK, pending(), look);
        done(looked.await?)
    }
}

/// Whether `commit` is checked out in the worktree of `git`.
pub(super) async fn is_at(git: &Arc<TaskGit>, commit: String) -> Result<bool, Error> {
    let git = git.clone();
    let head = spawn_blocking(move || git.head());
    let head = head.await.expect("reading a commit does not panic")?;
    Ok(head == commit)
}

/// What the Git gave that put the files back.
fn done<T>(worked: Worked<T>) -> Result<T, Error> {
    match worked {
        Worked::Done(done) => done,
        Worked::GoesOn(error) => Err(goes_on(error)),
        Worked::TimedOut => Err(Error::other(format!(
            "Git did not put the files back in {} s that it had written for a merge; the next run \
             tries it again, and `git status` in the worktree shows them",
            TO_PUT_BACK.as_secs()
        ))),
    }
}

/// Puts the files back that Git had written for a merge, if an earlier daemon ended before the branch
/// of `task` moved to that. A filter can hang, so Git is stopped at the `end`. `git_dir` is that of
/// the repository.
///
/// `still_runs` is why a process of the task may still run, if so. That can be the Git that writes
/// them, and then nothing is put back. Returns the same after this.
pub(crate) async fn put_back_left(
    steps: GitSteps<'_>,
    store: &mut EventStore,
    (task, git_dir): (&Task, &Path),
    end: Instant,
    still_runs: Option<String>,
) -> Option<String> {
    if still_runs.is_some() || task.state != TaskState::Verifying {
        return still_runs;
    }
    let limit = end.saturating_duration_since(Instant::now());
    let why = match steps.put_back(store, (task, git_dir), limit).await {
        Ok(Worked::GoesOn(error)) => return Some(describe(&goes_on(error))),
        Ok(Worked::TimedOut) => "it took too long".to_owned(),
        Ok(Worked::Done(Err(error))) | Err(error) => describe(&error),
        Ok(Worked::Done(Ok(()))) => return None,
    };
    tracing::warn!(
        project = steps.project.as_str(),
        task = %task.id,
        error = why,
        "could not put the files of a merge back"
    );
    None
}

/// Does `work` while there is the private directory `dir`.
fn with_dir<T>(dir: &Path, work: impl FnOnce() -> Result<T, Error>) -> Result<T, Error> {
    remove_dir(dir)?;
    private::create_dir(dir)
        .map_err(|error| Error::failed(format!("could not create {}", dir.display()), error))?;
    let worked = work();
    if let Err(error) = remove_dir(dir) {
        tracing::warn!(%error, "could not delete what Git has printed");
    }
    worked
}

pub(super) fn goes_on(error: Error) -> Error {
    Error::failed("could not stop Git, which merges for the task", error)
}
