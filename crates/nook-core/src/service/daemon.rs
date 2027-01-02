//! The daemon: one process per data directory that supervises child process groups and answers
//! clients on a Unix domain socket. The design follows `docs/platform-behavior.md`, sections 1 to
//! 3.
//!
//! The single-instance lock is an `flock` that the OS releases when the process dies, so a crashed
//! daemon leaves no stale lock. It is taken first, so the daemon that holds it may remove a socket
//! file that an earlier daemon left behind.

use std::fs::{self, Permissions};
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{FileTypeExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::pin::pin;
use std::sync::Arc;
use std::time::Duration;

use tokio::net::UnixListener;
use tokio::signal::unix::{Signal as SignalStream, SignalKind, signal};
use tokio::task::JoinSet;
use tokio::time::{sleep, timeout};

use crate::Error;
use crate::run::recovery::{Recovered, recover_within};
use crate::run::usage::Asker;
use crate::service::connection::{Closed, serve};
use crate::service::engine::Engine;
use crate::service::peer::Peer;
use crate::service::scheduler::{FOLLOW_INTERVAL, Scheduler};
use crate::system::environment::Environment;
use crate::system::lock::{ProjectLock, lock_error};
use crate::system::paths::{DATA_DIR, NookDir};
use crate::system::room::{LOOK_AGAIN, Machine, Told};
use crate::system::start_time::StartTime;
use crate::system::supervisor::{GRACE, Supervisor};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ended {
    Stopped,
    /// The daemon starts again with the program that is now where its own was.
    ToRestart,
}

/// The wait keeps a failure that persists, such as running out of descriptors, from making the loop
/// spin.
const ACCEPT_RETRY: Duration = Duration::from_millis(100);

const RECLAIM_INTERVAL: Duration = Duration::from_mins(10);

/// A task leaves only some megabytes behind, and most of it goes when the task is closed.
const LEFTOVERS_INTERVAL: Duration = Duration::from_hours(24);

const COMMITS_INTERVAL: Duration = Duration::from_secs(10);

/// In bytes without the terminating NUL: `sizeof(sockaddr_un.sun_path)` minus one
/// (`docs/platform-behavior.md`, section 3).
const SOCKET_PATH_LIMIT: usize = if cfg!(target_os = "macos") { 103 } else { 107 };

/// The holder's process ID in the lock file means nothing while the lock is free: the lock itself
/// is the truth.
fn take_lock(nook: &NookDir) -> Result<ProjectLock, Error> {
    let path = nook.daemon_lock();
    let mut lock = ProjectLock::try_acquire(&path)?.ok_or_else(|| Error::DaemonAlreadyRunning {
        dir: nook.root().to_path_buf(),
    })?;
    lock.write(&format!("{}\n", std::process::id()))
        .map_err(lock_error(&path))?;
    Ok(lock)
}

fn set_mode(path: &Path, mode: u32) -> Result<(), Error> {
    fs::set_permissions(path, Permissions::from_mode(mode)).map_err(socket_error(path))
}

fn socket_error(path: &Path) -> impl Fn(io::Error) -> Error {
    move |source| {
        Error::failed(
            format!("could not set up the daemon socket {}", path.display()),
            source,
        )
    }
}

/// The standard library's own error names neither the path nor the limit.
fn check_socket_path(path: &Path) -> Result<(), Error> {
    let len = path.as_os_str().as_bytes().len();
    if len > SOCKET_PATH_LIMIT {
        return Err(Error::other(format!(
            "the socket path {} is {len} bytes long, but the limit is {SOCKET_PATH_LIMIT}; use a \
             directory with a shorter path (set {DATA_DIR} to one)",
            path.display()
        )));
    }
    Ok(())
}

/// The caller holds the lock, so no other daemon is using it. Anything else at the path is left
/// alone, and the bind that follows reports it, also if nobody can look at the path.
fn remove_stale_socket(path: &Path) -> Result<(), Error> {
    if fs::symlink_metadata(path).is_ok_and(|found| found.file_type().is_socket()) {
        fs::remove_file(path).map_err(socket_error(path))?;
    }
    Ok(())
}

/// The caller holds the lock.
fn bind_socket(nook: &NookDir) -> Result<UnixListener, Error> {
    let path = nook.socket();
    // `NookDir::create` leaves the mode of an existing directory alone, and the directory is what
    // keeps other users away from the socket.
    set_mode(nook.root(), 0o700)?;
    check_socket_path(&path)?;
    remove_stale_socket(&path)?;
    let listener = UnixListener::bind(&path).map_err(socket_error(&path))?;
    set_mode(&path, 0o600)?;
    Ok(listener)
}

#[derive(Debug)]
pub struct Daemon {
    _lock: ProjectLock,
    nook: NookDir,
    supervisor: Arc<Supervisor>,
    scheduler: Scheduler,
    signals: (SignalStream, SignalStream),
    engine: Arc<Engine>,
    environment: Environment,
    recovered: Recovered,
    listener: UnixListener,
    socket: PathBuf,
    follow_interval: Duration,
}

impl Daemon {
    /// Must be called inside a Tokio runtime.
    ///
    /// The order matters. The signal handlers are installed before the lock is taken, because a
    /// test, or the process that started the daemon, may treat "the lock is held" as "the daemon is
    /// ready for `SIGTERM`". The tasks that an earlier daemon left active are recovered before the
    /// socket is bound, so no client sees them in a state that no daemon is driving.
    ///
    /// Everything that this waits for shares one limit, which is below the
    /// [`START_TIMEOUT`](crate::system::start_time::START_TIMEOUT) of the clients.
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
        let is_named = std::env::var_os(DATA_DIR).is_some();
        let environment = environment.with_data_in(nook.root(), is_named);
        let scheduler = Scheduler::new(nook.clone(), Arc::clone(&supervisor), environment.clone());
        // With its stores, so that it does not read all the events again.
        let recovered = recover_within(scheduler.stores(), time).await?;
        let listener = bind_socket(nook)?;
        tracing::info!(
            dir = %nook.root().display(),
            pid = std::process::id(),
            "daemon started"
        );
        Ok(Self {
            _lock: lock,
            nook: nook.clone(),
            supervisor,
            scheduler: scheduler.clone(),
            signals,
            engine: Arc::new(Engine::new(scheduler)),
            environment,
            recovered,
            listener,
            socket: nook.socket(),
            follow_interval: FOLLOW_INTERVAL,
        })
    }

    /// For a test that cannot wait for the usual interval.
    #[must_use]
    pub fn follow_every(self, interval: Duration) -> Self {
        Self {
            follow_interval: interval,
            ..self
        }
    }

    /// For a test, the file `told` says what room there is, see [`Told`].
    #[must_use]
    pub fn wait_for_room(self, told: Option<PathBuf>) -> Self {
        let room = self.supervisor.room();
        match told {
            Some(file) => room.measure_with(Told(file)),
            None => room.measure_with(Machine::default()),
        }
        self
    }

    /// Before a project's `[env]` and the task variables are applied.
    #[must_use]
    pub fn environment(&self) -> &Environment {
        &self.environment
    }

    #[must_use]
    pub fn supervisor(&self) -> &Supervisor {
        &self.supervisor
    }

    /// Serves clients until `SIGTERM` or `SIGINT`, until a client of a newer protocol version meets
    /// a daemon with no active task, or until no task is active after a client has asked for [a
    /// restart](crate::service::protocol::Request::RestartDaemon). Lets the tasks that it stopped
    /// record how they ended before it returns. Before a restart, clients that wait for an answer
    /// get a few seconds to receive it.
    pub async fn run(mut self) -> Result<Ended, Error> {
        let mut reclaiming = JoinSet::new();
        // No client is served yet, so all that is unfinished is of an earlier daemon. This comes
        // before the first agent starts, so that one that needs such an account waits for it.
        let accounts = self.scheduler.accounts().clone();
        let unfinished = accounts.unfinished();
        reclaiming.spawn(accounts.finish(unfinished));
        let Recovered {
            to_check,
            unsaid,
            uncounted,
        } = std::mem::take(&mut self.recovered);
        reclaiming.spawn(self.scheduler.look_again(unsaid));
        self.scheduler.check_again(to_check).await;
        self.scheduler.start_queued().await;
        let mut on_github = JoinSet::new();
        on_github.spawn(self.scheduler.clone().push_passed_tasks());
        let scheduler = self.scheduler.clone();
        on_github.spawn(scheduler.follow_pull_requests(self.follow_interval));
        // Dropping it aborts it too. A start that goes on finds the scheduler closed.
        let mut starting = JoinSet::new();
        let scheduler = self.scheduler.clone();
        starting.spawn(async move {
            // The next run of such a task would write into what is read.
            scheduler.count_left(uncounted).await;
            scheduler
                .start_planned_tasks(std::time::SystemTime::now)
                .await;
        });
        let scheduler = self.scheduler.clone();
        on_github.spawn(scheduler.report_to_issues(self.follow_interval));
        // By itself, so that no other round that hangs on a disk holds up a start.
        let scheduler = self.scheduler.clone();
        starting.spawn(scheduler.start_passed_over(self.follow_interval));
        let scheduler = self.scheduler.clone();
        reclaiming.spawn(scheduler.reclaim_unused(RECLAIM_INTERVAL, std::time::SystemTime::now));
        reclaiming.spawn(self.scheduler.clone().remove_leftovers(LEFTOVERS_INTERVAL));
        reclaiming.spawn(self.scheduler.clone().wait_for_room(LOOK_AGAIN));
        reclaiming.spawn(self.scheduler.clone().look_for_commits(COMMITS_INTERVAL));
        // Dropping it kills an agent that is being asked.
        let mut metering = JoinSet::new();
        let asker = Asker {
            nook: self.nook.clone(),
            accounts: self.scheduler.accounts().clone(),
        };
        metering.spawn(Arc::clone(self.engine.meter()).run_all(asker));
        metering.spawn(self.scheduler.clone().look_again_when_projects_change());
        let (terminate, interrupt) = &mut self.signals;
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
                // With no connection open, this branch is disabled for the iteration.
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
        remove_own_socket(&self.socket);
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

fn remove_own_socket(socket: &Path) {
    match fs::remove_file(socket) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => tracing::warn!(%error, "could not remove the socket"),
    }
}

#[cfg(test)]
mod tests;
