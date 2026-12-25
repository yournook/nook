//! Work of Nook itself with git that can be stopped like a gate.
//!
//! Git can run for minutes in a large worktree, and a filter such as Git LFS can hang. So all of it
//! runs in the process group of a [step](crate::step). The leader of that group does nothing but
//! keep it open until the work is done, and every git [joins it](in_group). So the group is
//! recorded, stopped, and after a crash found as that of a gate is.

use std::path::PathBuf;
use std::time::Duration;

use tokio::process::Command;
use tokio::sync::oneshot;
use tokio::task::spawn_blocking;

use crate::Error;
use crate::git::in_group;
use crate::step::{self, End, StepCommand};
use crate::store::EventStore;
use crate::supervisor::Supervisor;
use crate::task::TaskId;

/// How much longer than the work the leader lives. If the daemon crashes before it has recorded
/// the group, nothing else ends the leader.
const SPARE: Duration = Duration::from_mins(1);

/// What became of the work.
pub(super) enum Worked<T> {
    /// It is over. It failed if git was stopped.
    Done(Result<T, Error>),
    /// It took too long and was stopped.
    TimedOut,
    /// Why a process of it could not be stopped. It can still use what the work uses.
    GoesOn(Error),
}

/// Does `work` for the task `id` beside the process group `beside`, until `limit` has passed or
/// `over` completes. It blocks, and git may print to files in the directory `printed`, which
/// `work` has to create before it calls git.
///
/// But for [`Worked::GoesOn`], `work` has returned then and no process of it is left.
///
/// # Errors
///
/// Fails as [`step::run`] does. `work` has not begun then.
pub(super) async fn run<T: Send + 'static>(
    supervisor: &Supervisor,
    store: &mut EventStore,
    (id, beside): (TaskId, Option<u32>),
    limit: Duration,
    over: impl Future<Output = ()>,
    printed: PathBuf,
    work: impl FnOnce() -> Result<T, Error> + Send + 'static,
) -> Result<Worked<T>, Error> {
    let mut leader = Command::new("/bin/sleep");
    leader.arg(limit.saturating_add(SPARE).as_secs().to_string());
    let (started, group) = oneshot::channel();
    let mut command = StepCommand::without_logs("during-diff", leader);
    command.beside = beside;
    command.started = Some(started);
    let (working, is_done) = oneshot::channel::<()>();
    // A task of its own, because it is left alone if git cannot be stopped.
    let worked = tokio::spawn(async move {
        let _working = working;
        let group = group.await.ok()?;
        let worked = spawn_blocking(move || in_group(group, &printed, work)).await;
        Some(worked.expect("the work does not panic"))
    });
    let cancel = async {
        tokio::select! {
            () = over => {}
            _ = is_done => {}
        }
    };
    let ended = step::run(supervisor, store, id, command, limit, cancel).await?;
    if let Err(error) = ended.stopped {
        return Ok(Worked::GoesOn(error));
    }
    // The group is gone, or a shutdown is about to stop it. So git ends, and no other one starts.
    let worked = worked.await.expect("it does not panic");
    let worked = worked.expect("the step has started");
    Ok(match ended.end? {
        End::TimedOut => Worked::TimedOut,
        End::Exited(_) | End::Interrupted | End::Finished => Worked::Done(worked),
    })
}
