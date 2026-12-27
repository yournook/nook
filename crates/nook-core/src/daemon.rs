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
//! A client of a newer protocol version that finds the daemon idle makes it
//! stop, so the client can start a daemon of its own version.
//!
//! After an update, a client asks the daemon to start again. It then ends as soon as no task
//! is active, and whoever ran it starts the new program, see [`Ended`].
//!
//! The socket lives in the data directory, which only its owner can enter. The
//! single-instance lock is taken first, so the daemon that holds it may
//! remove a socket file that an earlier daemon left behind.

use std::fs::{self, File, Permissions, TryLockError};
use std::io::{self, Read};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{FileTypeExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::pin::pin;
use std::sync::Arc;
use std::time::Duration;

use rustix::process::Pid;
use tokio::net::UnixListener;
use tokio::signal::unix::{Signal as SignalStream, SignalKind, signal};
use tokio::task::JoinSet;
use tokio::time::{sleep, timeout};

use crate::Error;
use crate::connection::{Closed, serve};
use crate::engine::Engine;
use crate::environment::Environment;
use crate::lock::{ProjectLock, lock_error};
use crate::paths::NookDir;
use crate::peer::Peer;
use crate::project::ProjectName;
use crate::recovery::recover_within;
use crate::room::{LOOK_AGAIN, Machine, Told};
use crate::scheduler::{FOLLOW_INTERVAL, Scheduler};
pub use crate::start_time::START_TIMEOUT;
use crate::start_time::StartTime;
use crate::supervisor::{GRACE, Supervisor};
use crate::task::TaskId;
use crate::usage::Asker;

/// Why [`Daemon::run`] returned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ended {
    /// The daemon was told to stop.
    Stopped,
    /// The daemon is to start again, with the program that is now where its own was.
    ToRestart,
}

/// How long to wait after a failed `accept` before trying again, so that a
/// persistent failure such as running out of descriptors does not spin.
const ACCEPT_RETRY: Duration = Duration::from_millis(100);

/// How often is looked for build output that no task needs any more.
const RECLAIM_INTERVAL: Duration = Duration::from_mins(10);

/// How often is looked for what tasks left behind if none is closed. It is only some megabytes for
/// each task, and most of it goes when a task is closed.
const LEFTOVERS_INTERVAL: Duration = Duration::from_hours(24);

/// The longest socket path that binds, in bytes without the terminating NUL:
/// `sizeof(sockaddr_un.sun_path)` minus one, which is 104 - 1 on macOS and
/// 108 - 1 on Linux (`docs/platform-behavior.md`, section 3).
const SOCKET_PATH_LIMIT: usize = if cfg!(target_os = "macos") { 103 } else { 107 };

/// Creates the data directory and takes the lock that makes a daemon the only one in it.
/// The holder's process ID is written to the lock file, so that [`LockHolder::find`] can
/// tell who holds it. The ID means nothing while the lock is free: the lock itself is the
/// truth.
fn take_lock(nook: &NookDir) -> Result<ProjectLock, Error> {
    let path = nook.daemon_lock();
    let mut lock = ProjectLock::try_acquire(&path)?.ok_or_else(|| Error::DaemonAlreadyRunning {
        dir: nook.root().to_path_buf(),
    })?;
    lock.write(&format!("{}\n", std::process::id()))
        .map_err(lock_error(&path))?;
    Ok(lock)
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
    /// Fails if the lock file cannot be read or locked.
    pub fn find(nook: &NookDir) -> Result<Self, Error> {
        let path = nook.daemon_lock();
        let mut file = match File::open(&path) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Self::Nobody),
            Err(error) => return Err(lock_error(&path)(error)),
        };
        match file.try_lock_shared() {
            Ok(()) => return Ok(Self::Nobody),
            Err(TryLockError::WouldBlock) => {}
            Err(TryLockError::Error(source)) => return Err(lock_error(&path)(source)),
        }
        let mut content = String::new();
        file.read_to_string(&mut content)
            .map_err(lock_error(&path))?;
        Ok(Self::Daemon(
            content.trim().parse().ok().and_then(Pid::from_raw),
        ))
    }
}

/// Sets the permission bits of `path`.
fn set_mode(path: &Path, mode: u32) -> Result<(), Error> {
    fs::set_permissions(path, Permissions::from_mode(mode)).map_err(socket_error(path))
}

/// Builds the function that wraps an I/O error from setting up the socket.
fn socket_error(path: &Path) -> impl Fn(io::Error) -> Error {
    move |source| {
        Error::failed(
            format!("could not set up the daemon socket {}", path.display()),
            source,
        )
    }
}

/// Fails if `path` is too long to bind as a Unix domain socket. The standard
/// library's own error names neither the path nor the limit.
fn check_socket_path(path: &Path) -> Result<(), Error> {
    let len = path.as_os_str().as_bytes().len();
    if len > SOCKET_PATH_LIMIT {
        return Err(Error::other(format!(
            "the socket path {} is {len} bytes long, but the limit is {SOCKET_PATH_LIMIT}; use a \
             shorter home directory (set HOME to a shorter path)",
            path.display()
        )));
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
    _lock: ProjectLock,
    nook: NookDir,
    supervisor: Arc<Supervisor>,
    scheduler: Scheduler,
    signals: (SignalStream, SignalStream),
    engine: Arc<Engine>,
    environment: Environment,
    /// The tasks whose checks an earlier daemon left, to run them again.
    to_check: Vec<(ProjectName, TaskId)>,
    listener: UnixListener,
    socket: PathBuf,
    follow_interval: Duration,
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
    /// With the lock held, the daemon first keeps its program, in which the steps
    /// of the tasks start (see [`crate::launch`]), and refuses to start if that is
    /// gone or is replaced right then. If it is there and cannot be kept, as on a full disk, the log says so,
    /// and the daemon goes on with the path. Then it loads the environment of the user's
    /// login shell (see [`crate::environment`]) and refuses to start if that
    /// fails. Then it recovers the tasks that an earlier daemon left active
    /// (see [`crate::recovery`]) before it binds the socket, so no
    /// client sees them in a state that no daemon is driving. Then the data
    /// directory gets mode `0700`, a stale socket file is removed, and the new
    /// socket is bound with mode `0600`. Clients can connect once this
    /// returns. Everything that this waits for shares one limit, which is
    /// below the [`START_TIMEOUT`] of the clients.
    ///
    /// # Errors
    ///
    /// Returns [`Error::DaemonAlreadyRunning`] if another daemon runs. Also fails
    /// if a signal handler cannot be installed, if the lock file cannot be locked, if the
    /// program of the daemon is not there anymore, if the login shell gives no environment, if the project registry cannot be read, if the
    /// socket path is too long to bind, and if the directory or the socket cannot be set
    /// up.
    pub async fn start(nook: &NookDir) -> Result<Self, Error> {
        let time = StartTime::begin();
        let install = |kind| {
            signal(kind).map_err(|error| Error::failed("could not install a signal handler", error))
        };
        let signals = (
            install(SignalKind::terminate())?,
            install(SignalKind::interrupt())?,
        );
        let lock = take_lock(nook)?;
        // What follows can take many seconds, in which an update can replace the program.
        let supervisor = Arc::new(Supervisor::of_daemon(nook)?);
        let environment = Environment::from_login_shell(time).await?;
        let to_check = recover_within(nook, time).await?;
        let listener = bind_socket(nook)?;
        tracing::info!(
            dir = %nook.root().display(),
            pid = std::process::id(),
            "daemon started"
        );
        let scheduler = Scheduler::new(nook.clone(), Arc::clone(&supervisor), environment.clone());
        Ok(Self {
            _lock: lock,
            nook: nook.clone(),
            supervisor,
            scheduler: scheduler.clone(),
            signals,
            engine: Arc::new(Engine::new(scheduler)),
            environment,
            to_check,
            listener,
            socket: nook.socket(),
            follow_interval: FOLLOW_INTERVAL,
        })
    }

    /// Asks GitHub about the pull requests of the tasks once per `interval`, for a test
    /// that cannot wait for the usual one.
    #[must_use]
    pub fn follow_every(self, interval: Duration) -> Self {
        Self {
            follow_interval: interval,
            ..self
        }
    }

    /// Lets tasks and gates wait for space on the disks and for memory of this machine, or, for a
    /// test, for what the file `told` says, see [`Told`].
    #[must_use]
    pub fn wait_for_room(self, told: Option<PathBuf>) -> Self {
        let room = self.supervisor.room();
        match told {
            Some(file) => room.measure_with(Told(file)),
            None => room.measure_with(Machine::default()),
        }
        self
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

    /// Runs the checks again that an earlier daemon left, starts the queued tasks as far as slots
    /// are free, retries the failed tasks whose settings say so, pushes the tasks that pass, follows
    /// the pull requests on GitHub, writes the states of the tasks to their issues, removes what
    /// tasks no longer need, also what an earlier daemon had no time for, makes room on a disk that
    /// is too full and starts the tasks that wait for it, finds out how much of a
    /// plan is used while a client shows it, and serves clients until `SIGTERM` or `SIGINT`, or
    /// until a client of a newer protocol version meets a daemon with no active task. Then it
    /// removes the socket, starts no more queued tasks, shuts the supervisor down, lets the tasks
    /// it stopped record how they ended, and returns. Open connections end when it returns. The
    /// lock is released when the daemon is dropped on return.
    ///
    /// It also ends once no task is active after a client has asked for
    /// [a restart](crate::protocol::Request::RestartDaemon). Clients that wait for an answer,
    /// such as for the end of the last task, get a few seconds to receive it.
    ///
    /// # Errors
    ///
    /// Returns the error of [`Supervisor::shutdown`].
    pub async fn run(mut self) -> Result<Ended, Error> {
        let mut reclaiming = JoinSet::new();
        // No client is served yet, so all that is unfinished is of an earlier daemon. This comes
        // before the first agent starts, so that one that needs such an account waits for it.
        let accounts = self.scheduler.accounts().clone();
        let unfinished = accounts.unfinished();
        reclaiming.spawn(accounts.finish(unfinished));
        let to_check = std::mem::take(&mut self.to_check);
        self.scheduler.check_again(to_check).await;
        self.scheduler.start_queued().await;
        // Dropping the set aborts it.
        let mut on_github = JoinSet::new();
        on_github.spawn(self.scheduler.clone().push_passed_tasks());
        let scheduler = self.scheduler.clone();
        on_github.spawn(scheduler.follow_pull_requests(self.follow_interval));
        // Dropping it aborts it too. A start that goes on finds the scheduler closed.
        let mut starting = JoinSet::new();
        let scheduler = self.scheduler.clone();
        starting.spawn(scheduler.start_planned_tasks(std::time::SystemTime::now));
        let scheduler = self.scheduler.clone();
        on_github.spawn(scheduler.report_to_issues(self.follow_interval));
        let scheduler = self.scheduler.clone();
        reclaiming.spawn(scheduler.reclaim_unused(RECLAIM_INTERVAL, std::time::SystemTime::now));
        reclaiming.spawn(self.scheduler.clone().remove_leftovers(LEFTOVERS_INTERVAL));
        reclaiming.spawn(self.scheduler.clone().wait_for_room(LOOK_AGAIN));
        // Dropping it kills an agent that is being asked.
        let mut metering = JoinSet::new();
        let asker = Asker {
            nook: self.nook.clone(),
            accounts: self.scheduler.accounts().clone(),
        };
        metering.spawn(Arc::clone(self.engine.meter()).run_all(asker));
        let (terminate, interrupt) = &mut self.signals;
        // Dropping the set aborts the connections that are still open.
        let mut connections = JoinSet::new();
        let scheduler = self.scheduler.clone();
        let mut closed_to_restart = pin!(scheduler.closed_to_restart());
        let ended = loop {
            tokio::select! {
                // A daemon that has to stop takes no new client, which would lose its
                // request.
                biased;
                _ = terminate.recv() => {
                    tracing::info!("received SIGTERM");
                    break Ended::Stopped;
                }
                _ = interrupt.recv() => {
                    tracing::info!("received SIGINT");
                    break Ended::Stopped;
                }
                // Collect finished connections. With none open this branch is
                // disabled for the iteration.
                Some(closed) = connections.join_next() => {
                    if matches!(closed, Ok(Closed::ToStopDaemon)) {
                        tracing::info!(
                            "a client of a newer protocol version asked an idle daemon to stop"
                        );
                        break Ended::Stopped;
                    }
                }
                () = &mut closed_to_restart => {
                    tracing::info!("starting again after an update of nook");
                    break Ended::ToRestart;
                }
                accepted = self.listener.accept() => match accepted {
                    Ok((stream, _)) => {
                        let engine = Arc::clone(&self.engine);
                        let peer = Peer::of(&stream);
                        connections.spawn(async move {
                            serve(stream, peer, &engine).await.unwrap_or_else(|error| {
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
            }
        };
        match fs::remove_file(&self.socket) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => tracing::warn!(%error, "could not remove the socket"),
        }
        if ended == Ended::ToRestart {
            // One that waits for a task that is not active gets no answer.
            let _ = timeout(GRACE, self.engine.all_answered()).await;
        }
        // Closed first, or a task that ends in the shutdown would hand its slot
        // to a queued one.
        let mut running = self.scheduler.close();
        let stops = self.scheduler.keep_that_the_daemon_stops();
        let result = self.supervisor.shutdown_after(stops).await;
        let recorded = async { while running.join_next().await.is_some() {} };
        if timeout(GRACE, recorded).await.is_err() {
            tracing::warn!("tasks did not end in time; the next daemon records how they ended");
        }
        result.map(|()| ended)
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;
    use std::path::PathBuf;

    use nook_test_support::TempHome;

    use super::{Daemon, LockHolder, SOCKET_PATH_LIMIT, check_socket_path};
    use crate::Error;
    use crate::paths::NookDir;

    #[tokio::test]
    async fn a_second_daemon_on_the_same_directory_is_refused() {
        let home = TempHome::new();
        let nook = NookDir::new(home.nook_dir());
        let first = Daemon::start(&nook).await.unwrap();

        assert!(matches!(
            Daemon::start(&nook).await,
            Err(Error::DaemonAlreadyRunning { .. })
        ));
        // The one that was refused leaves the process ID of the first in the file.
        let holder = LockHolder::Daemon(Some(rustix::process::getpid()));
        assert_eq!(LockHolder::find(&nook).unwrap(), holder);
        let lock = std::fs::metadata(nook.daemon_lock()).unwrap();
        assert_eq!(lock.permissions().mode() & 0o777, 0o600);

        // Releasing the lock is checked across processes, in the CLI tests. Here
        // another test thread may fork a child that briefly holds a copy of
        // the descriptor, which would make a release check flaky.
        drop(first);
    }

    #[test]
    fn a_socket_path_is_checked_against_the_limit() {
        let path_of_len = |len| PathBuf::from(format!("/{}", "s".repeat(len - 1)));

        check_socket_path(&path_of_len(SOCKET_PATH_LIMIT)).unwrap();

        let message = check_socket_path(&path_of_len(SOCKET_PATH_LIMIT + 1))
            .unwrap_err()
            .to_string();
        let lengths = format!(
            " is {} bytes long, but the limit is {SOCKET_PATH_LIMIT};",
            SOCKET_PATH_LIMIT + 1
        );
        assert!(message.contains(&lengths), "{message}");
    }

    #[tokio::test]
    async fn a_daemon_whose_socket_path_is_too_long_names_the_path() {
        let home = TempHome::new();
        let nook = NookDir::new(home.path().join("n".repeat(SOCKET_PATH_LIMIT)));

        let error = Daemon::start(&nook).await.unwrap_err();

        let socket = nook.socket();
        assert_eq!(
            error.to_string(),
            format!(
                "the socket path {} is {} bytes long, but the limit is {SOCKET_PATH_LIMIT}; use a \
                 shorter home directory (set HOME to a shorter path)",
                socket.display(),
                socket.as_os_str().len()
            )
        );
    }
}
