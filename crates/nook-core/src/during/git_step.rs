//! Work of Nook itself with git that can be stopped like a gate.
//!
//! Git can run for minutes in a large worktree, and a filter such as Git LFS can hang. So all of it
//! runs in the process group of a [step](crate::step). The leader of that group does nothing but
//! keep it open until the work is done, and every git [joins it](in_group). So the group is
//! recorded, stopped, and after a crash found as that of a gate is.

use std::io::Write as _;
use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;

use tokio::process::Command;
use tokio::sync::oneshot;
use tokio::task::spawn_blocking;

use crate::Error;
use crate::git::in_group;
use crate::recovery::event::Leader;
use crate::spawn;
use crate::step::{self, End, StepCommand};
use crate::store::EventStore;
use crate::supervisor::{ProcessGroup, Supervisor};
use crate::task::TaskId;

/// What the leader does: it reads its standard output, which is a pipe that Nook holds open, and
/// ends with the line that comes once the work is done.
///
/// Only the leader proves to the next daemon that the group is this one, so it must not end before
/// git and its filters. It ignores the signal that asks the group to end, because a filter can do that
/// too, and the line comes once git and the filters have ended. If the daemon is gone, no line comes, so it stays,
/// but not for ever, and ends when the next daemon asks.
const LEADER: &str = "trap '' TERM; read -r line <&1 || { trap - TERM; exec sleep 86400; }";

/// What became of the work.
pub(super) enum Worked<T> {
    /// It is over. It failed if git was stopped.
    Done(Result<T, Error>),
    /// It took too long and was stopped.
    TimedOut,
    /// Why a process of it could not be stopped. The work was given up, and can go on at any time
    /// after this.
    GoesOn(Error),
}

/// Does `work` for the task `id` beside the process group of `beside`, until `limit` has passed or
/// `over` completes. It blocks, and git may print to files in the directory `printed`, which
/// `work` has to create before it calls git.
///
/// But for [`Worked::GoesOn`], `work` has returned then and no process of it is left.
///
/// # Errors
///
/// Fails as [`step::run`] does, or if no pipe can be opened. `work` has not begun then.
pub(super) async fn run<T: Send + 'static>(
    supervisor: &Supervisor,
    store: &mut EventStore,
    (id, beside): (TaskId, Option<Leader>),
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
    let mut command = StepCommand::without_logs("during-diff", leader, output);
    command.beside = beside;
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
            group.until_leader_is_alone().await;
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

#[cfg(test)]
mod tests {
    use std::process::Child;

    use tokio::time::{sleep, timeout};

    use super::*;

    /// Ends it also if the test panics.
    struct Leader(Child);

    impl Drop for Leader {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    impl Leader {
        fn has_ended(&mut self) -> bool {
            self.0.try_wait().unwrap().is_some()
        }

        /// Whether it has become the program that only stays.
        fn stays(&self) -> bool {
            let mut ps = std::process::Command::new("ps");
            ps.args(["-o", "args=", "-p", &self.0.id().to_string()]);
            let shown = spawn::output(&mut ps).unwrap().stdout;
            String::from_utf8(shown).unwrap().trim() == "sleep 86400"
        }
    }

    /// Git can go on without the daemon, and only the leader proves to the next one that the group is
    /// that of git.
    #[tokio::test]
    async fn the_leader_ends_with_the_work_and_stays_if_the_daemon_is_gone() {
        for is_done in [true, false] {
            let (read, mut open) = spawn::pipe().unwrap();
            let mut command = std::process::Command::new("/bin/sh");
            command.args(["-c", LEADER]);
            command.stdin(Stdio::null()).stdout(read);
            let mut leader = Leader(spawn::spawn_blocking(&mut command).unwrap());

            if is_done {
                open.write_all(b"\n").unwrap();
            }
            drop(open);

            let settled = async {
                while !leader.has_ended() && !leader.stays() {
                    sleep(Duration::from_millis(10)).await;
                }
            };
            timeout(Duration::from_mins(1), settled).await.unwrap();
            assert_eq!(leader.has_ended(), is_done);
            if !is_done {
                // The next daemon does not have to kill it.
                let id = rustix::process::Pid::from_child(&leader.0);
                rustix::process::kill_process(id, rustix::process::Signal::TERM).unwrap();
                let ended = async {
                    while !leader.has_ended() {
                        sleep(Duration::from_millis(10)).await;
                    }
                };
                timeout(Duration::from_mins(1), ended).await.unwrap();
            }
        }
    }
}
