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

use std::collections::HashMap;
use std::io;
use std::process::ExitStatus;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use pty_process::Pts;
use rustix::io::Errno;
use rustix::process::{Pid, Signal, kill_process_group, test_kill_process_group};
use tokio::process::Command;
use tokio::sync::{oneshot, watch};
use tokio::task::spawn_blocking;
use tokio::time::{Instant, sleep};

use crate::Error;
use crate::left::Trace;
use crate::room::Room;
use crate::spawn;

/// How long a process group gets to leave after `SIGTERM` before it is sent
/// `SIGKILL`.
pub(crate) const GRACE: Duration = Duration::from_secs(5);

/// How long to wait for a group to be gone after `SIGKILL`.
pub(crate) const KILL_DEADLINE: Duration = Duration::from_secs(5);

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
    /// What tells whether something that it started still runs.
    pub(crate) trace: Option<Trace>,
}

impl Spawned {
    /// Waits until the process exits. Processes it left in the group are not
    /// waited for.
    ///
    /// # Errors
    ///
    /// Fails if the exit status cannot be read.
    pub async fn wait(self) -> Result<ExitStatus, Error> {
        let pgid = self.pgid;
        let wait_error =
            |source| Error::failed(format!("could not wait for the process {pgid}"), source);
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
    /// Starts `command` as the leader of a new process group. Without a `terminal`,
    /// its standard input is closed. With one, it leads a session as well, and the
    /// terminal is its standard input, output, and error.
    ///
    /// A task reaps the leader as soon as it exits, whether or not anyone
    /// waits on the returned [`Spawned`].
    fn spawn(mut command: Command, terminal: Option<Pts>) -> Result<(Self, Spawned), Error> {
        command.kill_on_drop(false);
        let program = command.as_std().get_program().to_owned();
        let spawn_error = |source: io::Error| {
            Error::failed(
                format!("could not start {:?}", program.to_string_lossy()),
                source,
            )
        };
        let may_lead_session = terminal.is_some();
        let (mut child, pipe) = spawn::spawn_leader(command, terminal).map_err(spawn_error)?;
        let pgid = child
            .id()
            .and_then(|id| i32::try_from(id).ok())
            .and_then(Pid::from_raw)
            .ok_or_else(|| spawn_error(io::Error::other("the process has no valid process ID")))?;
        // Without it, the process runs as well.
        let trace = Trace::new(pipe)
            .inspect_err(|error| tracing::warn!(%error, "what a process leaves is not noticed"))
            .ok();
        let (sender, exit) = oneshot::channel();
        tokio::spawn(async move {
            // The receiver is gone when nobody waits for the process.
            let _ = sender.send(child.wait().await);
        });
        let group = Self {
            pgid,
            may_lead_session,
        };
        let pgid = group.id();
        Ok((group, Spawned { pgid, exit, trace }))
    }

    /// The group `pgid` that an earlier daemon started, or `None` for an ID
    /// that names no process group. It may have been that of an interactive agent.
    ///
    /// No group of Nook has the ID 1. To signal it would reach every process of the user,
    /// because `kill` takes -1 for all of them, so a record that is wrong must not lead there.
    pub(crate) fn orphan(pgid: u32) -> Option<Self> {
        if pgid <= 1 {
            return None;
        }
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

    /// Whether a process of the group may still do something. One that has exited stays in the
    /// group until its parent reaps it, which may never happen, for example in a container.
    pub(crate) fn may_run(&self) -> bool {
        if self.is_gone() {
            return false;
        }
        let is_member = |id| {
            let group = nix::unistd::getpgid(Some(nix::unistd::Pid::from_raw(id)));
            group.is_ok_and(|group| group.as_raw() == self.pgid.as_raw_pid())
        };
        process_ids().map_or(true, |ids| ids.into_iter().any(is_member))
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
/// Fails if a group still has a process after [`KILL_DEADLINE`].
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
            return Err(survived(&groups));
        }
        sleep(POLL_INTERVAL).await;
    }
}

/// Sends `SIGKILL` to every process group of `sessions`, which the IDs of their
/// leaders name, until no process is left in them.
///
/// # Errors
///
/// Fails if the processes cannot be listed, or a process is left after [`KILL_DEADLINE`].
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
            .map_err(|error| Error::failed("could not list the processes", error))?;
        if groups.is_empty() {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(survived(&groups));
        }
        for group in &groups {
            group.send(Signal::KILL);
        }
        sleep(POLL_INTERVAL).await;
    }
}

fn survived(groups: &[ProcessGroup]) -> Error {
    let pgids: Vec<_> = groups.iter().map(|group| group.id().to_string()).collect();
    Error::other(format!(
        "processes are still alive in the process groups {}",
        pgids.join(", ")
    ))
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

/// The IDs of all processes, as in [`parents`].
pub(crate) fn process_ids() -> io::Result<Vec<i32>> {
    Ok(parents()?.into_keys().collect())
}

/// The ID of every process with that of its parent, on Linux without those that have
/// exited. One of them keeps its session until its parent reaps it, which may never
/// happen. On macOS, `getsid` does not find it.
pub(crate) fn parents() -> io::Result<HashMap<i32, i32>> {
    #[cfg(target_os = "linux")]
    let parents = std::fs::read_dir("/proc")?
        .filter_map(|entry| {
            let entry = entry.ok()?;
            let id = entry.file_name().to_str()?.parse().ok()?;
            let stat = std::fs::read(entry.path().join("stat")).ok()?;
            Some((id, parent_in(&stat)?))
        })
        .collect();
    #[cfg(not(target_os = "linux"))]
    let parents = {
        let mut ps = std::process::Command::new("/bin/ps");
        let output = spawn::output(ps.args(["-A", "-o", "pid=,ppid="]))?;
        if !output.status.success() {
            return Err(io::Error::other(format!("ps failed: {}", output.status)));
        }
        String::from_utf8_lossy(&output.stdout)
            .lines()
            .filter_map(|line| {
                let (id, parent) = line.trim().split_once(' ')?;
                Some((id.parse().ok()?, parent.trim_start().parse().ok()?))
            })
            .collect()
    };
    Ok(parents)
}

/// The parent of the process whose `/proc/<id>/stat` on Linux is `stat`, or `None` if the
/// process has exited.
#[cfg(any(target_os = "linux", test))]
fn parent_in(stat: &[u8]) -> Option<i32> {
    // The state follows the name, which can contain any byte.
    let after_name = stat.rsplit(|&byte| byte == b')').next()?;
    let mut fields = str::from_utf8(after_name).ok()?.split_whitespace();
    match fields.next()? {
        "Z" | "X" => None,
        _ => fields.next()?.parse().ok(),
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
    /// The process groups of the agents that run, also while they are being stopped.
    agents: Mutex<Vec<u32>>,
    /// Holds `true` once the shutdown has begun.
    stopping: watch::Sender<bool>,
    /// Whether there is room for what is to start.
    room: Room,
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
            agents: Mutex::default(),
            stopping: watch::Sender::new(false),
            room: Room::default(),
        }
    }

    pub(crate) fn room(&self) -> &Room {
        &self.room
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        // The state stays valid when a holder panics: it is a plain list.
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn lock_agents(&self) -> MutexGuard<'_, Vec<u32>> {
        self.agents.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The process groups of the agents that run now. The ID of each is that of its leader.
    pub(crate) fn agents(&self) -> Vec<i32> {
        let agents = self.lock_agents();
        agents.iter().map(|id| id.cast_signed()).collect()
    }

    /// Like [`Supervisor::spawn`], for the agent of a task, which is one of
    /// [`Supervisor::agents`] until it is stopped.
    pub(crate) fn spawn_agent(
        &self,
        command: Command,
        terminal: Option<Pts>,
    ) -> Result<Spawned, Error> {
        // Locked before it starts, so that it cannot ask for something before it is known.
        let mut agents = self.lock_agents();
        let spawned = self.spawn(command, terminal)?;
        agents.push(spawned.pgid);
        Ok(spawned)
    }

    /// Starts `command` as the leader of a new process group, on the `terminal` if
    /// there is one, and with its standard input closed if not. Must be called
    /// inside a Tokio runtime.
    ///
    /// The output of a terminal has to be read until the process has exited, also
    /// while it is being stopped. On macOS, it does not finish its exit before that.
    ///
    /// # Errors
    ///
    /// Fails once shutdown has begun, or if the process cannot be started.
    pub fn spawn(&self, command: Command, terminal: Option<Pts>) -> Result<Spawned, Error> {
        let mut state = self.lock();
        let State::Accepting(groups) = &mut *state else {
            return Err(Error::daemon_stopping());
        };
        let (group, spawned) = ProcessGroup::spawn(command, terminal)?;
        groups.push(group);
        Ok(spawned)
    }

    /// Terminates the process group `pgid`, which this supervisor started, and
    /// waits until no process is left in it, nor in the session that an interactive
    /// agent led. A group that [`Supervisor::shutdown`]
    /// has taken over is left to it.
    ///
    /// # Errors
    ///
    /// Fails if the group still has a process after `SIGKILL`, or the processes of a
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
        self.lock_agents().retain(|&id| id != pgid);
        Ok(())
    }

    /// Waits until no process of the group `pgid` can do anything anymore, which a shutdown has
    /// taken over from [`Supervisor::stop`]. If the shutdown cannot stop it, this never completes.
    pub(crate) async fn left_to_shutdown(&self, pgid: u32) {
        let Some(group) = ProcessGroup::orphan(pgid) else {
            return;
        };
        while self.is_stopping() && group.may_run() {
            // Longer than for the other waits, because this lists all processes.
            sleep(10 * POLL_INTERVAL).await;
        }
    }

    /// Whether the shutdown has begun. It is set before the first
    /// process is signaled, so a process that the shutdown ended is always seen
    /// as such.
    pub(crate) fn is_stopping(&self) -> bool {
        matches!(*self.lock(), State::Stopping)
    }

    /// Completes when [`Supervisor::shutdown`] begins, also if it already has.
    pub(crate) async fn stopping(&self) {
        let mut stopping = self.stopping.subscribe();
        let begun = stopping.wait_for(|&yes| yes).await;
        begun.expect("the supervisor keeps the sender");
    }

    /// Stops accepting new processes, then terminates every process group
    /// started so far. A second call finds nothing left to stop.
    ///
    /// # Errors
    ///
    /// Fails if a group still has a process after `SIGKILL`.
    pub async fn shutdown(&self) -> Result<(), Error> {
        self.shutdown_after(async {}).await
    }

    /// Like [`shutdown`](Self::shutdown), and waits for `first` between the two: nothing starts
    /// anymore, and no process has got a signal from it yet. One that ends meanwhile counts as ended
    /// by the shutdown, because the system can be stopping everything of the user at the same time.
    ///
    /// # Errors
    ///
    /// Fails as [`shutdown`](Self::shutdown) does.
    pub(crate) async fn shutdown_after(
        &self,
        first: impl Future<Output = ()>,
    ) -> Result<(), Error> {
        let mut groups = match std::mem::replace(&mut *self.lock(), State::Stopping) {
            State::Accepting(groups) => groups,
            State::Stopping => Vec::new(),
        };
        self.stopping.send_replace(true);
        first.await;
        groups.retain(|group| !group.is_gone());
        tracing::info!(groups = groups.len(), "shutting down");
        terminate(groups, GRACE).await?;
        tracing::info!("shutdown complete");
        Ok(())
    }
}

#[cfg(test)]
mod tests;
