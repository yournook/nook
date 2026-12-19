//! Starting processes as leaders of their own process groups, and stopping the
//! groups.
//!
//! The design follows `docs/platform-behavior.md`, sections 1 and 2. A group is
//! stopped with `SIGTERM`, then `SIGKILL`, and is gone once it is empty.

use std::io;
use std::process::{ExitStatus, Stdio};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use rustix::io::Errno;
use rustix::process::{Pid, Signal, kill_process_group, test_kill_process_group};
use tokio::process::Command;
use tokio::sync::oneshot;
use tokio::time::{Instant, sleep};

use crate::Error;
use crate::event::ProcessGroupStarted;
use crate::recovery::boot_id;
use crate::store::EventStore;
use crate::task::TaskId;

/// How long a process group gets to leave after `SIGTERM` before it is sent
/// `SIGKILL`.
pub(crate) const GRACE: Duration = Duration::from_secs(5);

/// How long to wait for a group to be gone after `SIGKILL`.
const KILL_DEADLINE: Duration = Duration::from_secs(5);

/// How often the groups are checked while waiting for them to leave.
const POLL_INTERVAL: Duration = Duration::from_millis(10);

/// A process group to stop: one whose leader this daemon started, so its
/// group ID is the leader's process ID, or one that an earlier daemon left
/// behind.
///
/// A group is gone once no process is left in it. A leader that has exited but
/// is not yet reaped still counts, so the task that waits for the leader (see
/// [`ProcessGroup::spawn`]) must get to run before a group can be gone.
#[derive(Debug, Clone)]
pub(crate) struct ProcessGroup {
    pgid: Pid,
}

/// A process that a [`Supervisor`] started as the leader of its own process
/// group.
#[derive(Debug)]
pub struct Spawned {
    /// The ID of the process group, which is the ID of the process.
    pub pgid: u32,
    exit: oneshot::Receiver<io::Result<ExitStatus>>,
}

impl Spawned {
    /// Waits until the process exits. Processes it left in the group are not
    /// waited for.
    ///
    /// # Errors
    ///
    /// Returns [`Error::WaitProcess`] if the exit status cannot be read.
    pub async fn wait(self) -> Result<ExitStatus, Error> {
        let pgid = self.pgid;
        let wait_error = |source| Error::WaitProcess { pgid, source };
        self.exit
            .await
            .map_err(|_| {
                wait_error(io::Error::other(
                    "the task that waits for the process ended",
                ))
            })?
            .map_err(wait_error)
    }
}

impl ProcessGroup {
    /// Starts `command` as the leader of a new process group. Its standard
    /// input is closed.
    ///
    /// A task reaps the leader as soon as it exits, whether or not anyone
    /// waits on the returned [`Spawned`].
    fn spawn(mut command: Command) -> Result<(Self, Spawned), Error> {
        command
            .process_group(0)
            .kill_on_drop(false)
            .stdin(Stdio::null());
        let program = command
            .as_std()
            .get_program()
            .to_string_lossy()
            .into_owned();
        let spawn_error = |source| Error::SpawnProcess {
            program: program.clone(),
            source,
        };
        let mut child = command.spawn().map_err(spawn_error)?;
        let pgid = child
            .id()
            .and_then(|id| i32::try_from(id).ok())
            .and_then(Pid::from_raw)
            .ok_or_else(|| spawn_error(io::Error::other("the process has no valid process ID")))?;
        let (sender, exit) = oneshot::channel();
        tokio::spawn(async move {
            // The receiver is gone when nobody waits for the process.
            let _ = sender.send(child.wait().await);
        });
        let group = Self { pgid };
        let spawned = Spawned {
            pgid: group.id(),
            exit,
        };
        Ok((group, spawned))
    }

    /// The group `pgid` that an earlier daemon started, or `None` for an ID
    /// that names no process group.
    pub(crate) fn orphan(pgid: u32) -> Option<Self> {
        let pgid = Pid::from_raw(i32::try_from(pgid).ok()?)?;
        Some(Self { pgid })
    }

    pub(crate) fn id(&self) -> u32 {
        self.pgid.as_raw_nonzero().get().cast_unsigned()
    }

    /// Sends `signal` to the group. A group that is already gone is fine.
    fn send(&self, signal: Signal) {
        match kill_process_group(self.pgid, signal) {
            Ok(()) | Err(Errno::SRCH) => {}
            Err(error) => {
                tracing::warn!(pgid = self.id(), ?signal, %error, "could not signal the group");
            }
        }
    }

    /// Whether no process is left in the group.
    fn is_gone(&self) -> bool {
        test_kill_process_group(self.pgid) == Err(Errno::SRCH)
    }
}

/// Stops `groups`: `SIGTERM` to every group, then [`kill`] for the groups still
/// alive after `grace`.
///
/// # Errors
///
/// The errors of [`kill`].
pub(crate) async fn terminate(mut groups: Vec<ProcessGroup>, grace: Duration) -> Result<(), Error> {
    for group in &groups {
        group.send(Signal::TERM);
    }
    wait_until_gone(&mut groups, grace).await;
    if groups.is_empty() {
        return Ok(());
    }
    tracing::warn!(
        pgids = ?groups.iter().map(ProcessGroup::id).collect::<Vec<_>>(),
        "process groups ignored SIGTERM; sending SIGKILL"
    );
    kill(groups).await
}

/// Sends `SIGKILL` to `groups` until none has a process left. One signal is not
/// enough: on macOS it can miss a process that is being forked at that moment.
///
/// # Errors
///
/// Returns [`Error::ProcessGroupSurvived`] if a group still has a process after
/// [`KILL_DEADLINE`].
pub(crate) async fn kill(mut groups: Vec<ProcessGroup>) -> Result<(), Error> {
    let deadline = Instant::now() + KILL_DEADLINE;
    loop {
        for group in &groups {
            group.send(Signal::KILL);
        }
        groups.retain(|group| !group.is_gone());
        if groups.is_empty() {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(Error::ProcessGroupSurvived {
                pgids: groups.iter().map(ProcessGroup::id).collect(),
            });
        }
        sleep(POLL_INTERVAL).await;
    }
}

/// Removes the groups that are gone from `groups`, polling until none is left
/// or `timeout` has passed.
async fn wait_until_gone(groups: &mut Vec<ProcessGroup>, timeout: Duration) {
    let deadline = Instant::now() + timeout;
    loop {
        groups.retain(|group| !group.is_gone());
        if groups.is_empty() || Instant::now() >= deadline {
            return;
        }
        sleep(POLL_INTERVAL).await;
    }
}

/// Whether the supervisor starts new processes.
#[derive(Debug)]
enum State {
    /// Running; holds the groups started so far.
    Accepting(Vec<ProcessGroup>),
    /// Shutting down or shut down; starts nothing.
    Stopping,
}

/// Starts processes as leaders of their own process groups and stops them all
/// on shutdown.
#[derive(Debug)]
pub struct Supervisor {
    state: Mutex<State>,
}

impl Default for Supervisor {
    fn default() -> Self {
        Self::new()
    }
}

impl Supervisor {
    /// A supervisor that has started nothing. A [`Daemon`](crate::daemon::Daemon) has one; tests and
    /// callers that run without a daemon can make their own.
    #[must_use]
    pub fn new() -> Self {
        Self {
            state: Mutex::new(State::Accepting(Vec::new())),
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        // The state stays valid when a holder panics: it is a plain list.
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Starts `command` as the leader of a new process group, with its
    /// standard input closed. Must be called inside a Tokio runtime.
    ///
    /// # Errors
    ///
    /// Returns [`Error::DaemonStopping`] once shutdown has begun, and
    /// [`Error::SpawnProcess`] if the process cannot be started.
    pub fn spawn(&self, command: Command) -> Result<Spawned, Error> {
        let mut state = self.lock();
        let State::Accepting(groups) = &mut *state else {
            return Err(Error::DaemonStopping);
        };
        let (group, spawned) = ProcessGroup::spawn(command)?;
        groups.push(group);
        Ok(spawned)
    }

    /// Starts `command` like [`Supervisor::spawn`] and records its process
    /// group for `task`, so that the next daemon can stop it after a crash. If
    /// the group cannot be recorded, it is stopped again.
    ///
    /// # Errors
    ///
    /// Returns [`Error::ReadBootId`] if the boot ID cannot be read, and the
    /// errors of [`Supervisor::spawn`] and
    /// [`EventStore::record_process_group`].
    pub(crate) async fn spawn_for_task(
        &self,
        store: &mut EventStore,
        task: TaskId,
        command: Command,
    ) -> Result<Spawned, Error> {
        // Read before the process starts, so that a failure leaves no process.
        let boot_id = boot_id().map_err(Error::ReadBootId)?;
        let spawned = self.spawn(command)?;
        let started = ProcessGroupStarted {
            pgid: spawned.pgid,
            boot_id,
        };
        if let Err(error) = store.record_process_group(task, started) {
            if let Err(error) = self.stop(spawned.pgid).await {
                tracing::error!(%error, "could not stop a process group that was not recorded");
            }
            return Err(error);
        }
        Ok(spawned)
    }

    /// Terminates the process group `pgid`, which this supervisor started, and
    /// waits until no process is left in it. A group that [`Supervisor::shutdown`]
    /// has taken over is left to it.
    ///
    /// # Errors
    ///
    /// Returns [`Error::ProcessGroupSurvived`] if the group still has a
    /// process after `SIGKILL`. Shutdown then tries again.
    pub async fn stop(&self, pgid: u32) -> Result<(), Error> {
        let group = match &*self.lock() {
            State::Accepting(groups) => groups.iter().find(|group| group.id() == pgid).cloned(),
            State::Stopping => None,
        };
        let Some(group) = group else {
            return Ok(());
        };
        terminate(vec![group], GRACE).await?;
        if let State::Accepting(groups) = &mut *self.lock() {
            groups.retain(|group| group.id() != pgid);
        }
        Ok(())
    }

    /// Whether [`Supervisor::shutdown`] has begun. It is set before the first
    /// process is signaled, so a process that the shutdown ended is always seen
    /// as such.
    pub(crate) fn is_stopping(&self) -> bool {
        matches!(*self.lock(), State::Stopping)
    }

    /// Stops accepting new processes, then terminates every process group
    /// started so far. A second call finds nothing left to stop.
    ///
    /// # Errors
    ///
    /// Returns [`Error::ProcessGroupSurvived`] if a group still has a process
    /// after `SIGKILL`.
    pub async fn shutdown(&self) -> Result<(), Error> {
        let groups = match std::mem::replace(&mut *self.lock(), State::Stopping) {
            State::Accepting(groups) => groups,
            State::Stopping => Vec::new(),
        };
        tracing::info!(groups = groups.len(), "shutting down");
        terminate(groups, GRACE).await?;
        tracing::info!("shutdown complete");
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use nook_test_support::{TempHome, kill_process_group, live_processes_in_group, wait_until};
    use tokio::process::Command;

    use super::{ProcessGroup, Supervisor, terminate};
    use crate::Error;

    const LONG: Duration = Duration::from_secs(30);

    /// Kills the group when the test ends, even when it panics.
    struct KillGroup(u32);

    impl Drop for KillGroup {
        fn drop(&mut self) {
            kill_process_group(self.0);
        }
    }

    fn sleep_command() -> Command {
        let mut command = Command::new("sleep");
        command.arg("600");
        command
    }

    #[tokio::test]
    async fn spawn_after_shutdown_is_refused() {
        let supervisor = Supervisor::new();
        let pgid = supervisor.spawn(sleep_command()).unwrap().pgid;
        let _cleanup = KillGroup(pgid);

        supervisor.shutdown().await.unwrap();

        assert_eq!(live_processes_in_group(pgid), Vec::<u32>::new());
        assert!(matches!(
            supervisor.spawn(sleep_command()),
            Err(Error::DaemonStopping)
        ));
    }

    #[tokio::test]
    async fn terminate_kills_a_group_that_ignores_sigterm() {
        let home = TempHome::new();
        let ready = home.path().join("ready");
        // The shell and its `sleep` both ignore SIGTERM (an ignored signal
        // stays ignored across exec), so only SIGKILL stops them. The file
        // tells the test that the trap is in place.
        let mut command = Command::new("sh");
        command
            .args(["-c", r#"trap "" TERM; : > "$1"; sleep 600 & wait"#, "sh"])
            .arg(&ready);
        let (group, _spawned) = ProcessGroup::spawn(command).unwrap();
        let pgid = group.id();
        let _cleanup = KillGroup(pgid);
        wait_until(LONG, || {
            ready
                .exists()
                .then_some(())
                .ok_or("the trap is not set yet")
        });
        assert_ne!(live_processes_in_group(pgid), Vec::<u32>::new());

        let start = Instant::now();
        terminate(vec![group], Duration::from_millis(200))
            .await
            .unwrap();

        assert!(start.elapsed() >= Duration::from_millis(200));
        assert_eq!(live_processes_in_group(pgid), Vec::<u32>::new());
    }
}
