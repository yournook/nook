//! Starting processes as leaders of their own process groups, and stopping the
//! groups.
//!
//! The design follows `docs/platform-behavior.md`, sections 1 and 2. A group is
//! stopped with `SIGTERM`, then `SIGKILL`, and is gone once it is empty.
//!
//! An interactive agent runs on a pseudo-terminal and leads a session too
//! (sections 7 and 8). A shell with job control that it starts puts its jobs in
//! groups of their own, so after the group, every other group of the session is
//! killed.

mod error;

use std::io;
use std::process::{ExitStatus, Stdio};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

pub use error::SupervisorError;
use pty_process::Pty;
use rustix::io::Errno;
use rustix::process::{Pid, Signal, kill_process_group, test_kill_process_group};
use tokio::process::{Child, Command};
use tokio::sync::oneshot;
use tokio::task::spawn_blocking;
use tokio::time::{Instant, sleep};

use crate::Error;
use crate::event::ProcessGroupStarted;
use crate::recovery::boot_id;
use crate::spawn;
use crate::store::EventStore;
use crate::task::TaskId;
use crate::terminal::TerminalSize;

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
/// [`ProcessGroup::lead`]) must get to run before a group can be gone.
#[derive(Debug, Clone)]
pub(crate) struct ProcessGroup {
    pgid: Pid,
    /// Whether its leader may lead a session as well, whose other groups are then
    /// stopped with it.
    may_lead_session: bool,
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
    /// Returns [`SupervisorError::WaitProcess`] if the exit status cannot be read.
    pub async fn wait(self) -> Result<ExitStatus, Error> {
        let pgid = self.pgid;
        let wait_error = |source| Error::from(SupervisorError::WaitProcess { pgid, source });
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
        let spawn_error = spawn_error(&command);
        let child = spawn::spawn(&mut command).map_err(&spawn_error)?;
        Self::lead(child, false).map_err(spawn_error)
    }

    /// Starts `command` as the leader of a new session and process group, on a new
    /// terminal of `size`, which is its standard input, output, and error. The
    /// returned [`Pty`] is the other end of the terminal.
    ///
    /// The output has to be read until the leader has exited. On macOS, it does not
    /// finish its exit before that.
    fn spawn_on_terminal(
        mut command: Command,
        size: TerminalSize,
    ) -> Result<(Self, Spawned, Pty), Error> {
        // The new session is a new process group already. Asking for both fails.
        command.kill_on_drop(false);
        let spawn_error = spawn_error(&command);
        let (child, pty) = spawn::spawn_on_terminal(command, size).map_err(|error| {
            spawn_error(match error {
                pty_process::Error::Io(error) => error,
                error => io::Error::other(error.to_string()),
            })
        })?;
        let (group, spawned) = Self::lead(child, true).map_err(spawn_error)?;
        Ok((group, spawned, pty))
    }

    /// The group that `child` leads.
    fn lead(mut child: Child, may_lead_session: bool) -> io::Result<(Self, Spawned)> {
        let pgid = child
            .id()
            .and_then(|id| i32::try_from(id).ok())
            .and_then(Pid::from_raw)
            .ok_or_else(|| io::Error::other("the process has no valid process ID"))?;
        let (sender, exit) = oneshot::channel();
        tokio::spawn(async move {
            // The receiver is gone when nobody waits for the process.
            let _ = sender.send(child.wait().await);
        });
        let group = Self {
            pgid,
            may_lead_session,
        };
        let spawned = Spawned {
            pgid: group.id(),
            exit,
        };
        Ok((group, spawned))
    }

    /// The group `pgid` that an earlier daemon started, or `None` for an ID
    /// that names no process group. It may have been that of an interactive agent.
    pub(crate) fn orphan(pgid: u32) -> Option<Self> {
        let pgid = Pid::from_raw(i32::try_from(pgid).ok()?)?;
        Some(Self {
            pgid,
            may_lead_session: true,
        })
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

/// Kills a group when it is dropped, for a group whose work can be given up at any
/// time. A task goes on as [`kill`] does, and says so in the log if the group is not
/// gone then.
#[derive(Debug)]
pub(crate) struct KillOnDrop(Option<ProcessGroup>);

impl KillOnDrop {
    pub(crate) fn new(group: ProcessGroup) -> Self {
        Self(Some(group))
    }

    /// Kills the group and waits until it is gone, as [`kill`] does.
    pub(crate) async fn kill(mut self) -> Result<(), Error> {
        // Once it is gone, its ID can be that of another group.
        match self.0.take() {
            Some(group) => kill(vec![group]).await,
            None => Ok(()),
        }
    }
}

impl Drop for KillOnDrop {
    fn drop(&mut self) {
        let Some(group) = self.0.take() else {
            return;
        };
        // At once, in case the runtime is shutting down and runs no task anymore.
        group.send(Signal::KILL);
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            runtime.spawn(async move {
                if let Err(error) = kill(vec![group]).await {
                    tracing::warn!(%error, "a process group that nobody waits for is left");
                }
            });
        }
    }
}

/// Builds the function that wraps an I/O error from starting `command`.
fn spawn_error(command: &Command) -> impl Fn(io::Error) -> Error + use<> {
    let program = command
        .as_std()
        .get_program()
        .to_string_lossy()
        .into_owned();
    move |source| {
        Error::from(SupervisorError::SpawnProcess {
            program: program.clone(),
            source,
        })
    }
}

/// Stops `groups`: `SIGTERM` to every group, then [`kill`] for the groups still
/// alive after `grace`, and then [`kill_sessions`] for what is left of the
/// sessions that their leaders led.
///
/// # Errors
///
/// The errors of [`kill`] and [`kill_sessions`].
pub(crate) async fn terminate(groups: Vec<ProcessGroup>, grace: Duration) -> Result<(), Error> {
    let sessions = groups
        .iter()
        .filter(|group| group.may_lead_session)
        .map(|group| group.pgid)
        .collect();
    let groups = terminate_groups(groups, grace).await;
    let sessions = kill_sessions(sessions).await;
    groups.and(sessions)
}

async fn terminate_groups(mut groups: Vec<ProcessGroup>, grace: Duration) -> Result<(), Error> {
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
/// Returns [`SupervisorError::ProcessGroupSurvived`] if a group still has a process after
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
            return Err(SupervisorError::ProcessGroupSurvived {
                pgids: groups.iter().map(ProcessGroup::id).collect(),
            }
            .into());
        }
        sleep(POLL_INTERVAL).await;
    }
}

/// Sends `SIGKILL` to every process group of `sessions`, which the IDs of their
/// leaders name, until no process is left in them.
///
/// # Errors
///
/// Returns [`SupervisorError::ListProcesses`] if the processes cannot be listed, and
/// [`SupervisorError::ProcessGroupSurvived`] if a process is left after [`KILL_DEADLINE`].
async fn kill_sessions(sessions: Vec<Pid>) -> Result<(), Error> {
    if sessions.is_empty() {
        return Ok(());
    }
    let deadline = Instant::now() + KILL_DEADLINE;
    loop {
        let sessions = sessions.clone();
        let groups = spawn_blocking(move || groups_in(&sessions))
            .await
            .expect("listing the processes does not panic")
            .map_err(SupervisorError::ListProcesses)?;
        if groups.is_empty() {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(SupervisorError::ProcessGroupSurvived {
                pgids: groups.iter().map(ProcessGroup::id).collect(),
            }
            .into());
        }
        for group in &groups {
            group.send(Signal::KILL);
        }
        sleep(POLL_INTERVAL).await;
    }
}

/// The process groups that have a process in one of `sessions`.
fn groups_in(sessions: &[Pid]) -> io::Result<Vec<ProcessGroup>> {
    let mut groups: Vec<ProcessGroup> = Vec::new();
    for id in process_ids()? {
        // `rustix::process::getsid` panics for a kernel thread, whose session ID is
        // 0. An error means that the process has ended.
        let process = Some(nix::unistd::Pid::from_raw(id));
        let Ok(session) = nix::unistd::getsid(process) else {
            continue;
        };
        if !sessions
            .iter()
            .any(|leader| leader.as_raw_pid() == session.as_raw())
        {
            continue;
        }
        let group = nix::unistd::getpgid(process).ok();
        let Some(pgid) = group.and_then(|group| Pid::from_raw(group.as_raw())) else {
            continue;
        };
        if groups.iter().all(|group| group.pgid != pgid) {
            groups.push(ProcessGroup {
                pgid,
                may_lead_session: false,
            });
        }
    }
    Ok(groups)
}

/// The IDs of all processes, on Linux without those that have exited. One of them
/// keeps its session until its parent reaps it, which may never happen. On macOS,
/// `getsid` does not find it.
fn process_ids() -> io::Result<Vec<i32>> {
    #[cfg(target_os = "linux")]
    let ids = std::fs::read_dir("/proc")?
        .filter_map(|entry| {
            let entry = entry.ok()?;
            let id = entry.file_name().to_str()?.parse().ok()?;
            let stat = std::fs::read(entry.path().join("stat")).ok()?;
            // The state follows the name, which can contain any byte.
            let name_end = stat.iter().rposition(|&byte| byte == b')')?;
            let exited = matches!(stat.get(name_end + 2), Some(b'Z' | b'X'));
            (!exited).then_some(id)
        })
        .collect();
    #[cfg(not(target_os = "linux"))]
    let ids = {
        let mut ps = std::process::Command::new("/bin/ps");
        let output = spawn::output(ps.args(["-A", "-o", "pid="]))?;
        if !output.status.success() {
            return Err(io::Error::other(format!("ps failed: {}", output.status)));
        }
        String::from_utf8_lossy(&output.stdout)
            .split_whitespace()
            .filter_map(|id| id.parse().ok())
            .collect()
    };
    Ok(ids)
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

/// Records the process group of `spawned` for `task`.
fn record(
    store: &mut EventStore,
    task: TaskId,
    boot_id: String,
    spawned: &Spawned,
) -> Result<(), Error> {
    let pgid = spawned.pgid;
    store.record_process_group(task, ProcessGroupStarted { pgid, boot_id })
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
    /// [`SupervisorError::SpawnProcess`] if the process cannot be started.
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
    /// Returns [`SupervisorError::ReadBootId`] if the boot ID cannot be read, and the
    /// errors of [`Supervisor::spawn`] and
    /// [`EventStore::record_process_group`].
    pub(crate) async fn spawn_for_task(
        &self,
        store: &mut EventStore,
        task: TaskId,
        command: Command,
    ) -> Result<Spawned, Error> {
        // Read before the process starts, so that a failure leaves no process.
        let boot_id = boot_id().map_err(SupervisorError::ReadBootId)?;
        let spawned = self.spawn(command)?;
        if let Err(error) = record(store, task, boot_id, &spawned) {
            self.stop_unrecorded(&spawned).await;
            return Err(error);
        }
        Ok(spawned)
    }

    /// Starts `command` for `task` like [`Supervisor::spawn_for_task`], but on a new
    /// terminal of `size`. It leads a session as well, which is stopped with its
    /// process group. The returned [`Pty`] is the other end of the terminal.
    ///
    /// The output has to be read until the process has exited, also while it is
    /// being stopped. On macOS, it does not finish its exit before that.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Supervisor::spawn_for_task`].
    pub(crate) async fn spawn_on_terminal_for_task(
        &self,
        store: &mut EventStore,
        task: TaskId,
        command: Command,
        size: TerminalSize,
    ) -> Result<(Spawned, Pty), Error> {
        let boot_id = boot_id().map_err(SupervisorError::ReadBootId)?;
        let (spawned, pty) = {
            let mut state = self.lock();
            let State::Accepting(groups) = &mut *state else {
                return Err(Error::DaemonStopping);
            };
            let (group, spawned, pty) = ProcessGroup::spawn_on_terminal(command, size)?;
            groups.push(group);
            (spawned, pty)
        };
        if let Err(error) = record(store, task, boot_id, &spawned) {
            // Nobody reads the output, so the process could not finish its exit.
            drop(pty);
            self.stop_unrecorded(&spawned).await;
            return Err(error);
        }
        Ok((spawned, pty))
    }

    async fn stop_unrecorded(&self, spawned: &Spawned) {
        if let Err(error) = self.stop(spawned.pgid).await {
            tracing::error!(%error, "could not stop a process group that was not recorded");
        }
    }

    /// Terminates the process group `pgid`, which this supervisor started, and
    /// waits until no process is left in it, nor in the session that an interactive
    /// agent led. A group that [`Supervisor::shutdown`]
    /// has taken over is left to it.
    ///
    /// # Errors
    ///
    /// Returns [`SupervisorError::ProcessGroupSurvived`] if the group still has a
    /// process after `SIGKILL`, and [`SupervisorError::ListProcesses`] if the processes of a
    /// session cannot be found. Shutdown then tries again.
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
    /// Returns [`SupervisorError::ProcessGroupSurvived`] if a group still has a process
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

    use nook_test_support::{
        TempHome, kill_process_group, live_processes_in_group, run_until_stopped, wait_until,
    };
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

    fn endless_command() -> Command {
        let mut command = Command::new("sh");
        command.args(["-c", &format!("exec {}", run_until_stopped())]);
        command
    }

    #[tokio::test]
    async fn spawn_after_shutdown_is_refused() {
        let supervisor = Supervisor::new();
        let pgid = supervisor.spawn(endless_command()).unwrap().pgid;
        let _cleanup = KillGroup(pgid);

        supervisor.shutdown().await.unwrap();

        assert_eq!(live_processes_in_group(pgid), Vec::<u32>::new());
        assert!(matches!(
            supervisor.spawn(endless_command()),
            Err(Error::DaemonStopping)
        ));
    }

    #[tokio::test]
    async fn terminate_kills_a_group_that_ignores_sigterm() {
        let home = TempHome::new();
        let ready = home.path().join("ready");
        // The shell and its child both ignore SIGTERM (an ignored signal
        // stays ignored across exec), so only SIGKILL stops them. The file
        // tells the test that the trap is in place.
        let script = format!(r#"trap "" TERM; : > "$1"; {} & wait"#, run_until_stopped());
        let mut command = Command::new("sh");
        command.args(["-c", &script, "sh"]).arg(&ready);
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
