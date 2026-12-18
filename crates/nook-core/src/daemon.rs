//! The daemon: one process per data directory that supervises child process
//! groups, answers clients on a Unix domain socket, and stops its processes
//! when it is told to shut down.
//!
//! The design follows `docs/platform-behavior.md`, sections 1 to 3. The
//! single-instance lock is an `flock` that the OS releases when the process
//! dies, so a crashed daemon leaves no stale lock. Each supervised process
//! leads its own process group, and shutdown stops it with `SIGTERM`, then
//! `SIGKILL`, and waits until the group is empty.
//!
//! A client of another protocol version that finds the daemon idle makes it
//! stop, so the client can start a daemon of its own version.
//!
//! The socket lives in the data directory, which only its owner can enter. The
//! single-instance lock is taken first, so the daemon that holds it may
//! remove a socket file that an earlier daemon left behind.

use std::fs::{self, File, OpenOptions, Permissions, TryLockError};
use std::io::{self, Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{FileTypeExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{ExitStatus, Stdio};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use rustix::io::Errno;
use rustix::process::{Pid, Signal, kill_process_group, test_kill_process_group};
use tokio::net::UnixListener;
use tokio::process::Command;
use tokio::signal::unix::{Signal as SignalStream, SignalKind, signal};
use tokio::sync::oneshot;
use tokio::task::JoinSet;
use tokio::time::{Instant, sleep, timeout};

use crate::Error;
use crate::connection::{Closed, serve};
use crate::engine::Engine;
use crate::environment::Environment;
use crate::event::ProcessGroupStarted;
use crate::paths::NookDir;
use crate::recovery::{boot_id, recover};
use crate::scheduler::Scheduler;
use crate::store::EventStore;
use crate::task::TaskId;

/// How long a process group gets to leave after `SIGTERM` before it is sent
/// `SIGKILL`.
pub(crate) const GRACE: Duration = Duration::from_secs(5);

/// How long to wait for a group to be gone after `SIGKILL`.
const KILL_DEADLINE: Duration = Duration::from_secs(5);

/// How often the groups are checked while waiting for them to leave.
const POLL_INTERVAL: Duration = Duration::from_millis(10);

/// How long to wait after a failed `accept` before trying again, so that a
/// persistent failure such as running out of descriptors does not spin.
const ACCEPT_RETRY: Duration = Duration::from_millis(100);

/// The longest socket path that binds, in bytes without the terminating NUL:
/// `sizeof(sockaddr_un.sun_path)` minus one, which is 104 - 1 on macOS and
/// 108 - 1 on Linux (`docs/platform-behavior.md`, section 3).
const SOCKET_PATH_LIMIT: usize = if cfg!(target_os = "macos") { 103 } else { 107 };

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
    /// is written to the lock file, so that [`LockHolder::find`] can tell who
    /// holds it. The ID means nothing while the lock is free: the lock itself
    /// is the truth.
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

/// Who holds the lock of a data directory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LockHolder {
    /// No daemon runs.
    Nobody,
    /// A daemon runs, or is starting or stopping. Its process ID is `None` in
    /// the moment between taking the lock and writing the ID.
    Daemon(Option<Pid>),
}

impl LockHolder {
    /// Finds out who holds the lock of `nook`, without creating anything.
    ///
    /// Takes the lock for a moment if it is free. A daemon that starts in that
    /// moment exits as if another one were running.
    ///
    /// # Errors
    ///
    /// Returns [`Error::DaemonLock`] if the lock file cannot be read or locked.
    pub fn find(nook: &NookDir) -> Result<Self, Error> {
        let path = nook.daemon_lock();
        let lock_error = |source| Error::DaemonLock {
            path: path.clone(),
            source,
        };
        let mut file = match File::open(&path) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Self::Nobody),
            Err(error) => return Err(lock_error(error)),
        };
        match file.try_lock_shared() {
            Ok(()) => return Ok(Self::Nobody),
            Err(TryLockError::WouldBlock) => {}
            Err(TryLockError::Error(source)) => return Err(lock_error(source)),
        }
        let mut content = String::new();
        file.read_to_string(&mut content).map_err(lock_error)?;
        Ok(Self::Daemon(
            content.trim().parse().ok().and_then(Pid::from_raw),
        ))
    }
}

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

/// Stops `groups`: `SIGTERM` to every group, then `SIGKILL` to the groups still
/// alive after `grace`, then a wait of up to [`KILL_DEADLINE`].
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
    /// A supervisor that has started nothing. A [`Daemon`] has one; tests and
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
    pub async fn spawn_for_task(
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

/// Sets the permission bits of `path`.
fn set_mode(path: &Path, mode: u32) -> Result<(), Error> {
    fs::set_permissions(path, Permissions::from_mode(mode)).map_err(socket_error(path))
}

/// Builds the function that wraps an I/O error from setting up the socket.
fn socket_error(path: &Path) -> impl Fn(io::Error) -> Error {
    move |source| Error::DaemonSocket {
        path: path.to_path_buf(),
        source,
    }
}

/// Fails if `path` is too long to bind as a Unix domain socket. The standard
/// library's own error names neither the path nor the limit.
fn check_socket_path(path: &Path) -> Result<(), Error> {
    let len = path.as_os_str().as_bytes().len();
    if len > SOCKET_PATH_LIMIT {
        return Err(Error::SocketPathTooLong {
            path: path.to_path_buf(),
            len,
            limit: SOCKET_PATH_LIMIT,
        });
    }
    Ok(())
}

/// Removes the socket file an earlier daemon left behind. The caller holds
/// the lock, so no other daemon is using it. Anything else at the path is
/// left alone, and the bind that follows reports it.
fn remove_stale_socket(path: &Path) -> Result<(), Error> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_socket() => {
            fs::remove_file(path).map_err(socket_error(path))
        }
        Ok(_) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(socket_error(path)(error)),
    }
}

/// Makes the data directory private and binds the socket in it, readable and
/// writable only by the owner. The caller holds the lock.
fn bind_socket(nook: &NookDir) -> Result<UnixListener, Error> {
    let path = nook.socket();
    // `NookDir::create` leaves the mode of an existing directory alone, so set
    // it here: the directory is what keeps other users away from the socket.
    set_mode(nook.root(), 0o700)?;
    check_socket_path(&path)?;
    remove_stale_socket(&path)?;
    let listener = UnixListener::bind(&path).map_err(socket_error(&path))?;
    set_mode(&path, 0o600)?;
    Ok(listener)
}

/// A running daemon: it holds the lock of its data directory, answers clients
/// on its socket, and shuts down on `SIGTERM` or `SIGINT`.
#[derive(Debug)]
pub struct Daemon {
    _lock: DaemonLock,
    supervisor: Arc<Supervisor>,
    scheduler: Scheduler,
    signals: (SignalStream, SignalStream),
    engine: Arc<Engine>,
    environment: Environment,
    listener: UnixListener,
    socket: PathBuf,
}

impl Daemon {
    /// Installs the signal handlers, takes the lock of `nook`, and binds its
    /// socket. Must be called inside a Tokio runtime.
    ///
    /// The order matters. A test, or the process that started the daemon, may
    /// treat "the lock is held" as "the daemon is ready for `SIGTERM`". With
    /// the handlers installed first, that is true: a signal sent as soon as
    /// the lock is held cannot hit the default action and kill the process
    /// without a graceful shutdown.
    ///
    /// With the lock held, the daemon loads the environment of the user's
    /// login shell (see [`crate::environment`]) and refuses to start if that
    /// fails. Then it recovers the tasks that an earlier daemon left active
    /// (see [`crate::recovery`]) before it binds the socket, so no
    /// client sees them in a state that no daemon is driving. Then the data
    /// directory gets mode `0700`, a stale socket file is removed, and the new
    /// socket is bound with mode `0600`. Clients can connect once this
    /// returns.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InstallSignalHandler`] if a handler cannot be
    /// installed, the errors of [`DaemonLock::acquire`], among them
    /// [`Error::DaemonAlreadyRunning`], [`Error::LoginShell`], the errors of
    /// reading the project registry, [`Error::SocketPathTooLong`] if the socket path is too long
    /// to bind, and [`Error::DaemonSocket`] if the directory or the socket
    /// cannot be set up.
    pub async fn start(nook: &NookDir) -> Result<Self, Error> {
        let install = |kind| signal(kind).map_err(Error::InstallSignalHandler);
        let signals = (
            install(SignalKind::terminate())?,
            install(SignalKind::interrupt())?,
        );
        let lock = DaemonLock::acquire(nook)?;
        let environment = Environment::from_login_shell().await?;
        recover(nook).await?;
        let listener = bind_socket(nook)?;
        tracing::info!(
            dir = %nook.root().display(),
            pid = std::process::id(),
            "daemon started"
        );
        let supervisor = Arc::new(Supervisor::new());
        let scheduler = Scheduler::new(nook.clone(), Arc::clone(&supervisor), environment.clone());
        Ok(Self {
            _lock: lock,
            supervisor,
            scheduler: scheduler.clone(),
            signals,
            engine: Arc::new(Engine::new(scheduler)),
            environment,
            listener,
            socket: nook.socket(),
        })
    }

    /// The environment loaded from the login shell at start, before a
    /// project's `[env]` and the task variables are applied.
    #[must_use]
    pub fn environment(&self) -> &Environment {
        &self.environment
    }

    /// The supervisor that starts and stops this daemon's processes.
    #[must_use]
    pub fn supervisor(&self) -> &Supervisor {
        &self.supervisor
    }

    /// Starts the queued tasks that an earlier daemon left, as far as slots are
    /// free, then serves clients until `SIGTERM` or `SIGINT`, or until a client
    /// of another protocol version meets a daemon with no active task. Then it
    /// removes the socket, starts no more queued tasks, shuts the supervisor
    /// down, lets the tasks it stopped record how they ended, and returns. Open
    /// connections end when it returns. The lock is released when the daemon
    /// is dropped on return.
    ///
    /// # Errors
    ///
    /// Returns the error of [`Supervisor::shutdown`].
    pub async fn run(mut self) -> Result<(), Error> {
        self.scheduler.start_queued().await;
        let (terminate, interrupt) = &mut self.signals;
        // Dropping the set aborts the connections that are still open.
        let mut connections = JoinSet::new();
        loop {
            tokio::select! {
                _ = terminate.recv() => {
                    tracing::info!("received SIGTERM");
                    break;
                }
                _ = interrupt.recv() => {
                    tracing::info!("received SIGINT");
                    break;
                }
                accepted = self.listener.accept() => match accepted {
                    Ok((stream, _)) => {
                        let engine = Arc::clone(&self.engine);
                        connections.spawn(async move {
                            serve(stream, &engine).await.unwrap_or_else(|error| {
                                tracing::debug!(%error, "a connection ended with an error");
                                Closed::ByClient
                            })
                        });
                    }
                    Err(error) => {
                        tracing::warn!(%error, "could not accept a connection");
                        sleep(ACCEPT_RETRY).await;
                    }
                },
                // Collect finished connections. With none open this branch is
                // disabled for the iteration.
                Some(closed) = connections.join_next() => {
                    if matches!(closed, Ok(Closed::ToStopDaemon)) {
                        tracing::info!(
                            "a client of another protocol version asked an idle daemon to stop"
                        );
                        break;
                    }
                }
            }
        }
        match fs::remove_file(&self.socket) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => tracing::warn!(%error, "could not remove the socket"),
        }
        // Closed first, or a task that ends in the shutdown would hand its slot
        // to a queued one.
        let mut running = self.scheduler.close();
        let result = self.supervisor.shutdown().await;
        let ended = async { while running.join_next().await.is_some() {} };
        if timeout(GRACE, ended).await.is_err() {
            tracing::warn!("tasks did not end in time; the next daemon marks them as error");
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::time::{Duration, Instant};

    use nook_test_support::{TempHome, kill_process_group, live_processes_in_group, wait_until};
    use tokio::process::Command;

    use super::{
        Daemon, ProcessGroup, SOCKET_PATH_LIMIT, Supervisor, check_socket_path, terminate,
    };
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

    #[tokio::test]
    async fn a_second_daemon_on_the_same_directory_is_refused() {
        let home = TempHome::new();
        let nook = NookDir::new(home.nook_dir());
        let first = Daemon::start(&nook).await.unwrap();

        assert!(matches!(
            Daemon::start(&nook).await,
            Err(Error::DaemonAlreadyRunning { .. })
        ));

        // Releasing the lock is checked across processes, in the CLI tests. Here
        // another test thread may fork a child that briefly holds a copy of
        // the descriptor, which would make a release check flaky.
        drop(first);
    }

    #[test]
    fn a_socket_path_is_checked_against_the_limit() {
        let path_of_len = |len| PathBuf::from(format!("/{}", "s".repeat(len - 1)));

        check_socket_path(&path_of_len(SOCKET_PATH_LIMIT)).unwrap();

        let error = check_socket_path(&path_of_len(SOCKET_PATH_LIMIT + 1)).unwrap_err();
        assert!(
            matches!(
                error,
                Error::SocketPathTooLong { len, limit, .. }
                    if len == SOCKET_PATH_LIMIT + 1 && limit == SOCKET_PATH_LIMIT
            ),
            "{error:?}"
        );
    }

    #[tokio::test]
    async fn a_daemon_whose_socket_path_is_too_long_names_the_path() {
        let home = TempHome::new();
        let nook = NookDir::new(home.path().join("n".repeat(SOCKET_PATH_LIMIT)));

        let error = Daemon::start(&nook).await.unwrap_err();

        let socket = nook.socket();
        let Error::SocketPathTooLong { path, len, limit } = &error else {
            panic!("expected SocketPathTooLong, got {error:?}");
        };
        assert_eq!(path, &socket);
        assert_eq!(*len, socket.as_os_str().len());
        assert_eq!(*limit, SOCKET_PATH_LIMIT);
        let message = error.to_string();
        assert!(message.contains(&socket.display().to_string()), "{message}");
        assert!(message.contains(&len.to_string()), "{message}");
        assert!(message.contains(&limit.to_string()), "{message}");
    }
}
