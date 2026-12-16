//! The daemon: one process per data directory that supervises child process
//! groups and stops them when it is told to shut down.
//!
//! The design follows `docs/platform-behavior.md`, sections 1 and 2. The
//! single-instance lock is an `flock` that the OS releases when the process
//! dies, so a crashed daemon leaves no stale lock. Each supervised process
//! leads its own process group, and shutdown stops it with `SIGTERM`, then
//! `SIGKILL`, and waits until the group is empty.

use std::fs::{File, OpenOptions, TryLockError};
use std::io::{self, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::process::Stdio;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use rustix::io::Errno;
use rustix::process::{Pid, Signal, kill_process_group, test_kill_process_group};
use tokio::process::{Child, Command};
use tokio::signal::unix::{Signal as SignalStream, SignalKind, signal};
use tokio::time::{Instant, sleep};

use crate::Error;
use crate::paths::NookDir;

/// How long a process group gets to leave after `SIGTERM` before it is sent
/// `SIGKILL`.
const GRACE: Duration = Duration::from_secs(5);

/// How long to wait for a group to be gone after `SIGKILL`.
const KILL_DEADLINE: Duration = Duration::from_secs(5);

/// How often the groups are checked while waiting for them to leave.
const POLL_INTERVAL: Duration = Duration::from_millis(10);

/// The exclusive lock that makes a daemon the only one for a data directory.
///
/// The lock is an `flock` on `<data dir>/daemon.lock`. The OS releases it when
/// the last descriptor of the file closes, which happens when the value is
/// dropped or the process dies for any reason, `SIGKILL` included.
///
/// The descriptor must never be handed to a child process, or the child would
/// keep the lock after the daemon is gone. The standard library opens files
/// with `O_CLOEXEC`, so a child started with `Command` does not inherit it.
#[derive(Debug)]
pub struct DaemonLock(
    #[expect(
        dead_code,
        reason = "the file is held open for its lock and never read"
    )]
    File,
);

impl DaemonLock {
    /// Creates the data directory and takes the lock. The holder's process ID
    /// is written to the lock file, so a person or a test can see who holds
    /// it. The ID is informational: the lock itself is the truth.
    ///
    /// # Errors
    ///
    /// Returns [`Error::DaemonAlreadyRunning`] if another process holds the
    /// lock, and [`Error::DaemonLock`] if the directory or the file cannot be
    /// created or locked.
    pub fn acquire(nook: &NookDir) -> Result<Self, Error> {
        let path = nook.daemon_lock();
        let lock_error = |source| Error::DaemonLock {
            path: path.clone(),
            source,
        };
        nook.create().map_err(lock_error)?;
        // No truncation: a daemon that loses the race must leave the holder's
        // process ID in the file.
        let mut file = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(false)
            .mode(0o600)
            .open(&path)
            .map_err(lock_error)?;
        match file.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => {
                return Err(Error::DaemonAlreadyRunning {
                    dir: nook.root().to_path_buf(),
                });
            }
            Err(TryLockError::Error(source)) => return Err(lock_error(source)),
        }
        file.set_len(0)
            .and_then(|()| writeln!(file, "{}", std::process::id()))
            .map_err(lock_error)?;
        Ok(Self(file))
    }
}

/// A supervised child that leads its own process group, so its group ID is
/// its process ID.
#[derive(Debug)]
pub(crate) struct ProcessGroup {
    child: Child,
    pgid: Pid,
}

impl ProcessGroup {
    /// Starts `command` as the leader of a new process group. Its standard
    /// input is closed.
    fn spawn(mut command: Command) -> Result<Self, Error> {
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
        let child = command.spawn().map_err(spawn_error)?;
        let pgid = child
            .id()
            .and_then(|id| i32::try_from(id).ok())
            .and_then(Pid::from_raw)
            .ok_or_else(|| spawn_error(io::Error::other("the process has no valid process ID")))?;
        Ok(Self { child, pgid })
    }

    fn id(&self) -> u32 {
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

    /// Whether the leader is reaped and no process is left in the group.
    fn is_gone(&mut self) -> bool {
        // An error from `try_wait` means the leader cannot be waited for, so
        // only the group check can tell.
        let leader_reaped = !matches!(self.child.try_wait(), Ok(None));
        leader_reaped && test_kill_process_group(self.pgid) == Err(Errno::SRCH)
    }
}

/// Stops `groups`: `SIGTERM` to every group, then `SIGKILL` to the groups still
/// alive after `grace`, then a wait of up to [`KILL_DEADLINE`].
///
/// The agent timeouts of a later issue stop their processes the same way.
///
/// # Errors
///
/// Returns [`Error::ProcessGroupSurvived`] if a group still has a process
/// after `SIGKILL` and the deadline.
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
    for group in &groups {
        group.send(Signal::KILL);
    }
    wait_until_gone(&mut groups, KILL_DEADLINE).await;
    if groups.is_empty() {
        Ok(())
    } else {
        Err(Error::ProcessGroupSurvived {
            pgids: groups.iter().map(ProcessGroup::id).collect(),
        })
    }
}

/// Removes the groups that are gone from `groups`, polling until none is left
/// or `timeout` has passed.
async fn wait_until_gone(groups: &mut Vec<ProcessGroup>, timeout: Duration) {
    let deadline = Instant::now() + timeout;
    loop {
        groups.retain_mut(|group| !group.is_gone());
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

impl Supervisor {
    fn new() -> Self {
        Self {
            state: Mutex::new(State::Accepting(Vec::new())),
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        // The state stays valid when a holder panics: it is a plain list.
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Starts `command` as the leader of a new process group, with its
    /// standard input closed, and returns the group ID. Must be called inside
    /// a Tokio runtime.
    ///
    /// # Errors
    ///
    /// Returns [`Error::DaemonStopping`] once shutdown has begun, and
    /// [`Error::SpawnProcess`] if the process cannot be started.
    pub fn spawn(&self, command: Command) -> Result<u32, Error> {
        let mut state = self.lock();
        let State::Accepting(groups) = &mut *state else {
            return Err(Error::DaemonStopping);
        };
        let group = ProcessGroup::spawn(command)?;
        let pgid = group.id();
        groups.push(group);
        Ok(pgid)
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

/// A running daemon: it holds the lock of its data directory and shuts down
/// on `SIGTERM` or `SIGINT`.
#[derive(Debug)]
pub struct Daemon {
    _lock: DaemonLock,
    supervisor: Supervisor,
    signals: (SignalStream, SignalStream),
}

impl Daemon {
    /// Installs the signal handlers, then takes the lock of `nook`. Must be
    /// called inside a Tokio runtime.
    ///
    /// The order matters. A test, or the process that started the daemon, may
    /// treat "the lock is held" as "the daemon is ready for `SIGTERM`". With
    /// the handlers installed first, that is true: a signal sent as soon as
    /// the lock is held cannot hit the default action and kill the process
    /// without a graceful shutdown.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InstallSignalHandler`] if a handler cannot be
    /// installed, and the errors of [`DaemonLock::acquire`], among them
    /// [`Error::DaemonAlreadyRunning`].
    pub fn start(nook: &NookDir) -> Result<Self, Error> {
        let install = |kind| signal(kind).map_err(Error::InstallSignalHandler);
        let signals = (
            install(SignalKind::terminate())?,
            install(SignalKind::interrupt())?,
        );
        let lock = DaemonLock::acquire(nook)?;
        tracing::info!(dir = %nook.root().display(), "daemon started");
        Ok(Self {
            _lock: lock,
            supervisor: Supervisor::new(),
            signals,
        })
    }

    /// The supervisor that starts and stops this daemon's processes.
    #[must_use]
    pub fn supervisor(&self) -> &Supervisor {
        &self.supervisor
    }

    /// Waits for `SIGTERM` or `SIGINT`, shuts the supervisor down, and returns.
    /// The lock is released when the daemon is dropped on return.
    ///
    /// # Errors
    ///
    /// Returns the error of [`Supervisor::shutdown`].
    pub async fn run(mut self) -> Result<(), Error> {
        let (terminate, interrupt) = &mut self.signals;
        tokio::select! {
            _ = terminate.recv() => tracing::info!("received SIGTERM"),
            _ = interrupt.recv() => tracing::info!("received SIGINT"),
        }
        self.supervisor.shutdown().await
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use nook_test_support::{TempHome, kill_process_group, live_processes_in_group, wait_until};
    use tokio::process::Command;

    use super::{Daemon, ProcessGroup, Supervisor, terminate};
    use crate::Error;
    use crate::paths::NookDir;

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
        let pgid = supervisor.spawn(sleep_command()).unwrap();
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
        let group = ProcessGroup::spawn(command).unwrap();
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

    #[tokio::test]
    async fn a_second_daemon_on_the_same_directory_is_refused() {
        let home = TempHome::new();
        let nook = NookDir::new(home.nook_dir());
        let first = Daemon::start(&nook).unwrap();

        assert!(matches!(
            Daemon::start(&nook),
            Err(Error::DaemonAlreadyRunning { .. })
        ));

        // Releasing the lock is checked across processes, in the CLI tests. Here
        // another test thread may fork a child that briefly holds a copy of
        // the descriptor, which would make a release check flaky.
        drop(first);
    }
}
