//! Work of Nook itself with git that can be stopped like a gate.
//!
//! Git can run for minutes in a large worktree, and a filter such as Git LFS can hang. So all of it
//! runs in the process group of a [step](crate::run::step). The leader of that group does nothing
//! but keep it open until the work is done, and every git [joins it](in_group). So the group is
//! recorded, stopped, and after a crash found as that of a gate is.

use std::fs;
use std::io::Write as _;
use std::os::unix::ffi::OsStrExt as _;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use tokio::process::Command;
use tokio::sync::oneshot;
use tokio::task::spawn_blocking;

use crate::Error;
use crate::records::store::EventStore;
use crate::records::task::TaskId;
use crate::run::step::{self, End, StepCommand};
use crate::system::files::remove_dir;
use crate::system::paths::MERGE;
use crate::system::private;
use crate::system::spawn;
use crate::system::supervisor::git_group::in_group;
use crate::system::supervisor::{ProcessGroup, Supervisor};

/// What the leader does: it reads its standard output, which is a pipe that Nook holds open, and
/// ends with the line that comes once the work is done.
///
/// Only the leader proves to the next daemon that the group is this one, so it must not end before
/// git and its filters. It ignores the signal that asks the group to end, because a filter can do that
/// too, and the line comes once git and the filters have ended. If the daemon is gone, no line comes, so it stays,
/// but not for ever, and ends when the next daemon asks.
const LEADER: &str = "trap '' TERM; read -r line <&1 || { trap - TERM; exec sleep 86400; }";

/// What became of the work.
pub(crate) enum Worked<T> {
    /// It is over. It failed if git was stopped.
    Done(Result<T, Error>),
    /// It took too long and was stopped.
    TimedOut,
    /// Why a process of it could not be stopped. The work was given up, and can go on at any time
    /// after this.
    GoesOn(Error),
}

/// Does `work` for the task `id` as `step` until `limit` has passed or `over` completes. It blocks,
/// and git may print to files in the directory `printed`, which `work` has to create before it calls
/// git.
///
/// But for [`Worked::GoesOn`], `work` has returned then and no process of it is left.
///
/// # Errors
///
/// Fails as [`step::run`] does, or if no pipe can be opened. `work` has not begun then.
pub(crate) async fn run<T: Send + 'static>(
    supervisor: &Supervisor,
    store: &mut EventStore,
    (id, step): (TaskId, &str),
    limit: Duration,
    over: impl Future<Output = ()>,
    printed: PathBuf,
    work: impl FnOnce() -> Result<T, Error> + Send + 'static,
) -> Result<Worked<T>, Error> {
    let (read, open) =
        spawn::pipe().map_err(|error| Error::failed("could not open a pipe", error))?;
    let mut leader = Command::new("/bin/sh");
    leader.args(["-c", LEADER]);
    let output = [read.into(), Stdio::null()];
    let (started, group) = oneshot::channel();
    let mut command = StepCommand::without_logs(step, leader, output);
    command.started = Some(started);
    // A task of its own, because it is left alone if git cannot be stopped.
    let joining = supervisor.joining();
    let worked = tokio::spawn(async move {
        let mut open = open;
        let group = group.await.ok()?;
        // The leader outlives the signal that ends the step. So the work learns from the next git, which
        // does not start, that it is over.
        let worked = spawn_blocking(move || in_group((joining, group), &printed, work)).await;
        // A filter can outlive git, and then only the leader still proves the group.
        if let Some(group) = ProcessGroup::orphan(group) {
            // A git that is stopped fails. What one leaves that has done its work would hold up the
            // task, and is stopped once the leader has ended.
            let is_done = matches!(worked, Ok(Ok(_)));
            group.until_leader_is_alone(!is_done).await;
        }
        // The leader is gone already if the step was stopped.
        let _ = open.write_all(b"\n");
        Some(worked.expect("the work does not panic"))
    });
    let ended = step::run(supervisor, store, id, command, limit, over).await?;
    if let Err(error) = ended.stopped {
        return Ok(Worked::GoesOn(error));
    }
    // The group is gone, so git has ended and no other one starts.
    let worked = worked.await.expect("it does not panic");
    // There is none if the step was over before the leader ran.
    let not_begun = || Err(Error::other("git was stopped before it started"));
    Ok(match ended.end? {
        End::TimedOut => Worked::TimedOut,
        End::Exited(_) | End::Interrupted | End::Finished => {
            Worked::Done(worked.unwrap_or_else(not_begun))
        }
    })
}

/// Like [`run`], but `work` gets the private directory `dir`, which is there only meanwhile.
pub(crate) async fn run_in<T: Send + 'static>(
    supervisor: &Supervisor,
    store: &mut EventStore,
    step: (TaskId, &str),
    limit: Duration,
    over: impl Future<Output = ()>,
    dir: PathBuf,
    work: impl FnOnce(&Path) -> Result<T, Error> + Send + 'static,
) -> Result<Worked<T>, Error> {
    let work = {
        let dir = dir.clone();
        move || with_dir(&dir, work)
    };
    run(supervisor, store, step, limit, over, dir, work).await
}

/// Does `work` while there is the private directory `dir`.
fn with_dir<T>(dir: &Path, work: impl FnOnce(&Path) -> Result<T, Error>) -> Result<T, Error> {
    remove_dir(dir)?;
    private::create_dir(dir)
        .map_err(|error| Error::failed(format!("could not create {}", dir.display()), error))?;
    let worked = work(dir);
    if let Err(error) = remove_dir(dir) {
        tracing::warn!(%error, "could not delete the files of a step that nobody needs anymore");
    }
    worked
}

/// Deletes what is left in `dir`, the directory of a project, from every run of an earlier daemon.
/// A run whose Git could not be stopped can have left something although its task has ended.
pub(crate) fn remove_left(dir: &Path) {
    // There is none before the first task.
    for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
        if entry.file_name().as_bytes().starts_with(MERGE.as_bytes())
            && let Err(error) = remove_dir(&entry.path())
        {
            tracing::warn!(%error, "could not delete the files of a merge that an earlier daemon left");
        }
    }
}

#[cfg(test)]
mod tests;
