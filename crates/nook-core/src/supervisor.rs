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
use std::io::{self, PipeReader};
use std::path::{Path, PathBuf};
use std::process::ExitStatus;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use pty_process::Pts;
use rustix::io::Errno;
use rustix::process::{Pid, Signal, kill_process_group, test_kill_process_group};
use tokio::process::{Child, Command};
use tokio::sync::{oneshot, watch};
use tokio::task::spawn_blocking;
use tokio::time::{Instant, sleep, timeout};

use crate::Error;
use crate::launch::program::Program;
use crate::launch::{self, Launch, Output, not_started};
use crate::left::Trace;
use crate::paths::NookDir;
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
    /// waits on the returned [`Spawned`]. For `pipe`, see [`spawn::spawn_leader`].
    fn spawn(
        mut command: Command,
        terminal: Option<Pts>,
        pipe: &Path,
    ) -> Result<(Self, Spawned), Error> {
        command.kill_on_drop(false);
        let program = command.as_std().get_program().to_owned();
        let may_lead_session = terminal.is_some();
        spawn::spawn_leader(command, terminal, pipe)
            .and_then(|(child, pipe)| Self::lead(child, pipe, may_lead_session))
            .map_err(|error| not_started(&program, error))
    }

    /// Like [`spawn`](Self::spawn), but the process first waits in the program `nook`, and becomes
    /// `command` only once the returned [`Launch`] lets it go.
    fn launch(
        nook: Option<&Path>,
        command: &Command,
        output: Output,
        pipe: &Path,
    ) -> Result<(Self, (Spawned, Launch)), Error> {
        let program = command.as_std().get_program();
        // It can be gone although it was there when the daemon started.
        let nook = nook.filter(|nook| nook.exists()).ok_or_else(|| {
            let why = "could not find the nook executable, which starts it";
            not_started(program, io::Error::other(why))
        })?;
        let (mut waiting, terminal) = launch::waiting(nook, command, output);
        waiting.kill_on_drop(false);
        let may_lead_session = terminal.is_some();
        let start = || {
            let started = spawn::spawn_leader_with_socket(waiting, terminal, pipe)?;
            let (child, pipe, socket) = started;
            let (group, spawned) = Self::lead(child, pipe, may_lead_session)?;
            // If this fails, the socket is closed, which ends the process.
            let launch = Launch::new(command, socket)?;
            Ok((group, (spawned, launch)))
        };
        start().map_err(|error| not_started(program, error))
    }

    /// The group that `child` leads, which has the write end of `pipe`.
    fn lead(
        mut child: Child,
        pipe: PipeReader,
        may_lead_session: bool,
    ) -> io::Result<(Self, Spawned)> {
        let pgid = child
            .id()
            .and_then(|id| i32::try_from(id).ok())
            .and_then(Pid::from_raw)
            .ok_or_else(|| io::Error::other("the process has no valid process ID"))?;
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
    pub(crate) fn send(&self, signal: Signal) {
        match kill_process_group(self.pgid, signal) {
            Ok(()) | Err(Errno::SRCH) => {}
            Err(error) => {
                tracing::warn!(pgid = self.id(), ?signal, %error, "could not signal the group");
            }
        }
    }

    /// Whether no process is left in the group.
    pub(crate) fn is_gone(&self) -> bool {
        test_kill_process_group(self.pgid) == Err(Errno::SRCH)
    }

    /// Whether a process of the group may still do something. One that has exited stays in the
    /// group until its parent reaps it, which may never happen, for example in a container.
    fn may_run(&self) -> bool {
        if self.is_gone() {
            return false;
        }
        process_ids().map_or(true, |ids| ids.into_iter().any(|id| self.has(id)))
    }

    /// Waits until the leader is alone in the group, but not longer than a group gets to end. A group
    /// that is being stopped is killed by then. Sends no signal.
    pub(crate) async fn until_leader_is_alone(&self) {
        self.until_alone_within(GRACE, process_ids).await;
    }

    /// Does what [`until_leader_is_alone`](Self::until_leader_is_alone) says, but not for longer than
    /// `limit`, also if a `list` hangs.
    async fn until_alone_within(
        &self,
        limit: Duration,
        list: impl Fn() -> io::Result<Vec<i32>> + Clone + Send + 'static,
    ) {
        if timeout(limit, self.until_alone_in(list)).await.is_err() {
            tracing::warn!(pgid = self.id(), "the leader may not be alone in its group");
        }
    }

    /// Waits until the leader is alone among the processes that `list` returns. That can take long,
    /// or hang, so it runs on another thread.
    async fn until_alone_in(
        &self,
        list: impl Fn() -> io::Result<Vec<i32>> + Clone + Send + 'static,
    ) {
        loop {
            let (group, list) = (self.clone(), list.clone());
            let is_alone = move || {
                // If nobody knows, others can be there.
                list().is_ok_and(|ids| {
                    let mut others =
                        { ids.into_iter() }.filter(|&id| id != group.pgid.as_raw_pid());
                    !others.any(|id| group.has(id))
                })
            };
            let is_alone = spawn_blocking(is_alone).await;
            if is_alone.expect("listing the processes does not panic") {
                return;
            }
            // Longer than for the other waits, because this lists all processes.
            sleep(10 * POLL_INTERVAL).await;
        }
    }

    /// Whether the process `id` is in the group.
    fn has(&self, id: i32) -> bool {
        let group = nix::unistd::getpgid(Some(nix::unistd::Pid::from_raw(id)));
        group.is_ok_and(|group| group.as_raw() == self.pgid.as_raw_pid())
    }

    /// Whether the process `id` is stopped with this [`orphan`](Self::orphan): it is in the
    /// group, or in the session that the leader of the group led.
    pub(crate) fn reaches(&self, id: i32) -> bool {
        let session = nix::unistd::getsid(Some(nix::unistd::Pid::from_raw(id)));
        self.has(id) || session.is_ok_and(|session| session.as_raw() == self.pgid.as_raw_pid())
    }

    /// Sends `SIGKILL` to the group of each of the processes `ids` that this
    /// [`orphan`](Self::orphan) still [reaches](Self::reaches).
    pub(crate) fn kill_groups_of(&self, ids: impl Iterator<Item = u32>) {
        let mut killed = Vec::new();
        for id in ids.map(u32::cast_signed) {
            let group = nix::unistd::getpgid(Some(nix::unistd::Pid::from_raw(id)));
            let group = group.map_or(0, |group| group.as_raw().cast_unsigned());
            if self.reaches(id)
                && !killed.contains(&group)
                && let Some(group) = Self::orphan(group)
            {
                group.send(Signal::KILL);
                killed.push(group.id());
            }
        }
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

/// Does what [`kill_within`] says, within [`KILL_DEADLINE`].
///
/// # Errors
///
/// The errors of [`kill_within`].
pub(crate) async fn kill(groups: Vec<ProcessGroup>) -> Result<(), Error> {
    kill_within(groups, KILL_DEADLINE).await
}

/// Sends `SIGKILL` to `groups` until none has a process left. One signal is not
/// enough: on macOS it can miss a process that is being forked at that moment.
///
/// # Errors
///
/// Fails if a group still has a process after `limit`.
pub(crate) async fn kill_within(
    mut groups: Vec<ProcessGroup>,
    limit: Duration,
) -> Result<(), Error> {
    let deadline = Instant::now() + limit;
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
pub(crate) async fn wait_until_gone(groups: &mut Vec<ProcessGroup>, timeout: Duration) {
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
    Accepting(Vec<Known>),
    /// Shutting down or shut down; starts nothing.
    Stopping,
}

/// A group that a [`Supervisor`] started.
#[derive(Debug)]
struct Known {
    group: ProcessGroup,
    /// Whether it is being stopped, so that nothing can join it anymore.
    is_over: bool,
}

/// Holds the lock on what a [`Supervisor`] knows. That stays valid when a holder panics: it is a
/// plain list.
fn locked(state: &Mutex<State>) -> MutexGuard<'_, State> {
    state.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Starts processes in groups that a [`Supervisor`] has started already.
#[derive(Debug, Clone)]
pub(crate) struct Joining(Arc<Mutex<State>>);

impl Joining {
    /// Starts `command` in the group `pgid`, where the caller may block. A group that is being
    /// stopped takes no process anymore, because that would miss the signal that the others got.
    ///
    /// # Errors
    ///
    /// Fails if the group is being stopped or is gone, or if the process cannot be started.
    pub(crate) fn start(
        &self,
        pgid: u32,
        command: &mut std::process::Command,
    ) -> io::Result<std::process::Child> {
        use std::os::unix::process::CommandExt as _;

        // Until it has started, so that the signal comes either after that or not at all.
        let state = locked(&self.0);
        let takes_it = |known: &Known| known.group.id() == pgid && !known.is_over;
        match &*state {
            State::Accepting(groups) if groups.iter().any(takes_it) => {}
            _ => return Err(io::Error::other("the step that it belongs to is over")),
        }
        command.process_group(pgid.cast_signed());
        spawn::spawn_blocking(command)
    }

    /// For the group `pgid`, which no supervisor started.
    #[cfg(test)]
    pub(crate) fn of(pgid: u32) -> Self {
        let known = Known {
            group: ProcessGroup::orphan(pgid).unwrap(),
            is_over: false,
        };
        Self(Arc::new(Mutex::new(State::Accepting(vec![known]))))
    }
}

/// Starts processes as leaders of their own process groups and stops them all
/// on shutdown.
#[derive(Debug)]
pub struct Supervisor {
    state: Arc<Mutex<State>>,
    /// The process groups of the agents that run, also while they are being stopped.
    agents: Mutex<Vec<u32>>,
    /// Holds `true` once the shutdown has begun.
    stopping: watch::Sender<bool>,
    /// Whether there is room for what is to start.
    room: Room,
    /// The program in which a step [waits](launch), or `None` if its path is not known.
    nook: Option<Program>,
    /// The name that the pipe of each step has until it is open, see [`spawn::spawn_leader`].
    pipe: PathBuf,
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
        Self::with(launch::program::running().ok().map(Program::at))
    }

    /// Like [`new`](Self::new), for the daemon of `nook`. Its steps also start after another version
    /// of `nook` was put in the place of its own.
    ///
    /// # Errors
    ///
    /// Fails as [`launch::program::of_daemon`] does.
    pub(crate) fn of_daemon(nook: &NookDir) -> Result<Self, Error> {
        let program = launch::program::of_daemon(nook)?;
        Ok(Self {
            // The `TMPDIR` of whoever started the daemon can go long before the daemon does. Its lock
            // is in this directory, so no other one uses the name.
            pipe: nook.trace_pipe(),
            ..Self::with(Some(program))
        })
    }

    /// Like [`new`](Self::new), for a caller that is not the program `nook`. Its steps wait in
    /// `nook`, which can be any program that does what [`launch::wait`] says.
    #[must_use]
    pub fn with_program(nook: PathBuf) -> Self {
        Self::with(Some(Program::at(nook)))
    }

    fn with(nook: Option<Program>) -> Self {
        Self {
            state: Arc::new(Mutex::new(State::Accepting(Vec::new()))),
            agents: Mutex::default(),
            stopping: watch::Sender::new(false),
            room: Room::default(),
            nook,
            pipe: std::env::temp_dir().join(format!("nook-{}.pipe", std::process::id())),
        }
    }

    pub(crate) fn room(&self) -> &Room {
        &self.room
    }

    /// What lets others start processes in the groups of this supervisor.
    pub(crate) fn joining(&self) -> Joining {
        Joining(Arc::clone(&self.state))
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        locked(&self.state)
    }

    fn lock_agents(&self) -> MutexGuard<'_, Vec<u32>> {
        self.agents.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The process groups of the agents that run now. The ID of each is that of its leader.
    pub(crate) fn agents(&self) -> Vec<i32> {
        let agents = self.lock_agents();
        agents.iter().map(|id| id.cast_signed()).collect()
    }

    /// Like [`Supervisor::spawn`], for a step of a task. The process [waits](launch) until the
    /// returned [`Launch`] lets it go. Only then it becomes `command`, with the environment that is
    /// set for it and nothing else.
    ///
    /// If it `is_agent`, it is one of [`Supervisor::agents`] until it is stopped.
    pub(crate) fn launch(
        &self,
        command: &Command,
        output: Output,
        is_agent: bool,
    ) -> Result<(Spawned, Launch), Error> {
        let start = || {
            // Right before it is started, because another file can be there at any time.
            let nook = self.nook.as_ref().map(Program::path);
            ProcessGroup::launch(nook, command, output, &self.pipe)
        };
        let (spawned, launch) = self.start(start)?;
        if is_agent {
            // It cannot ask for something before it is known, because it still waits.
            self.lock_agents().push(spawned.pgid);
        }
        Ok((spawned, launch))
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
        self.start(|| ProcessGroup::spawn(command, terminal, &self.pipe))
    }

    /// Lets `start` start a group, which is known to the shutdown from then on.
    fn start<T>(
        &self,
        start: impl FnOnce() -> Result<(ProcessGroup, T), Error>,
    ) -> Result<T, Error> {
        let mut state = self.lock();
        let State::Accepting(groups) = &mut *state else {
            return Err(Error::daemon_stopping());
        };
        let (group, started) = start()?;
        groups.push(Known {
            group,
            is_over: false,
        });
        Ok(started)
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
        let group = match &mut *self.lock() {
            State::Accepting(groups) => {
                let known = groups.iter_mut().find(|known| known.group.id() == pgid);
                known.map(|known| {
                    known.is_over = true;
                    known.group.clone()
                })
            }
            State::Stopping => None,
        };
        let Some(group) = group else {
            return Ok(());
        };
        terminate(vec![group], GRACE).await?;
        if let State::Accepting(groups) = &mut *self.lock() {
            groups.retain(|known| known.group.id() != pgid);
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
        let known = match std::mem::replace(&mut *self.lock(), State::Stopping) {
            State::Accepting(groups) => groups,
            State::Stopping => Vec::new(),
        };
        let mut groups: Vec<_> = known.into_iter().map(|known| known.group).collect();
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
mod tests {
    use std::io;
    use std::process::Stdio;
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    use nook_test_support::{
        TempHome, kill_process_group, live_processes_in_group, run_until_stopped, wait_until,
    };
    use tokio::process::Command;

    use super::{
        GRACE, Output, ProcessGroup, Supervisor, kill_within, parent_in, parents, process_ids,
        terminate,
    };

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

    /// No signal is sent here: with these IDs, it would reach far more than one group.
    #[test]
    fn a_recorded_id_that_stands_for_more_than_a_group_is_none() {
        for id in [0, 1, u32::MAX] {
            assert!(ProcessGroup::orphan(id).is_none(), "{id}");
        }
        assert_eq!(ProcessGroup::orphan(2).unwrap().id(), 2);
    }

    #[test]
    fn every_process_that_runs_is_listed_with_its_parent() {
        let own = i32::try_from(std::process::id()).unwrap();
        let parent = i32::try_from(std::os::unix::process::parent_id()).unwrap();

        let ids = process_ids().unwrap();
        assert!(ids.contains(&own) && ids.contains(&parent), "{ids:?}");
        let parents = parents().unwrap();
        assert_eq!(parents.get(&own), Some(&parent));
        assert!(parents.contains_key(&parent));
        // `Peer::of` relies on it.
        assert!(!parents.contains_key(&0));
    }

    #[test]
    fn the_parent_is_read_from_the_file_of_linux_whatever_the_name_of_the_process() {
        for (stat, parent) in [
            (&b"12 (sh) S 7 12 12 0 -1"[..], Some(7)),
            (b"12 (a b) R 3) S 7 12 12 0 -1", Some(7)),
            (b"12 (\xff) R 7 12 12 0 -1", Some(7)),
            (b"12 (sh) Z 7 12 12 0 -1", None),
            (b"12 (sh) X 7 12 12 0 -1", None),
            (b"", None),
        ] {
            let text = String::from_utf8_lossy(stat);
            assert_eq!(parent_in(stat), parent, "{text}");
        }
    }

    #[tokio::test]
    async fn an_agent_is_known_from_its_start_until_it_is_stopped() {
        let supervisor = Supervisor::new();
        // They are known also while they wait.
        let step = |is_agent| {
            let output = Output::To([Stdio::null(), Stdio::null()]);
            let launched = supervisor.launch(&endless_command(), output, is_agent);
            let (spawned, waits) = launched.unwrap();
            (KillGroup(spawned.pgid), waits)
        };
        let ((first, _waits), (second, _too)) = (step(true), step(true));
        let _check = step(false);
        let ids = [&first, &second].map(|group| i32::try_from(group.0).unwrap());

        assert_eq!(supervisor.agents(), ids);
        supervisor.stop(first.0).await.unwrap();
        assert_eq!(supervisor.agents(), ids[1..]);
    }

    #[tokio::test]
    async fn spawn_after_shutdown_is_refused() {
        let supervisor = Supervisor::new();
        let pgid = supervisor.spawn(endless_command(), None).unwrap().pgid;
        let _cleanup = KillGroup(pgid);

        supervisor.shutdown().await.unwrap();

        assert_eq!(live_processes_in_group(pgid), Vec::<u32>::new());
        assert_eq!(
            supervisor
                .spawn(endless_command(), None)
                .unwrap_err()
                .to_string(),
            "the daemon is stopping and accepts no new processes"
        );
    }

    #[tokio::test]
    async fn a_process_joins_only_a_group_of_the_supervisor_that_goes_on() {
        let supervisor = Supervisor::new();
        let start = || {
            KillGroup(
                supervisor
                    .spawn(endless_command(), None)
                    .expect("it starts")
                    .pgid,
            )
        };
        let (stopped, goes_on) = (start(), start());
        let joining = supervisor.joining();
        // It would end by itself, but only the group says whether it was started.
        let join = |pgid| joining.start(pgid, &mut std::process::Command::new("true"));
        for group in [&stopped, &goes_on] {
            assert!(join(group.0).unwrap().wait().unwrap().success());
        }

        supervisor.stop(stopped.0).await.unwrap();

        // One that no supervisor started is refused too, though it is there.
        let own = rustix::process::getpgrp().as_raw_nonzero().get();
        for pgid in [stopped.0, own.cast_unsigned()] {
            let error = join(pgid).unwrap_err();
            assert_eq!(error.to_string(), "the step that it belongs to is over");
        }
        assert!(join(goes_on.0).unwrap().wait().unwrap().success());
        supervisor.shutdown().await.unwrap();
        join(goes_on.0).unwrap_err();
    }

    #[tokio::test]
    async fn a_process_that_nobody_reaps_does_not_hold_up_what_is_left_to_the_shutdown() {
        let supervisor = Supervisor::new();
        supervisor.shutdown().await.unwrap();
        let mut command = std::process::Command::new("true");
        std::os::unix::process::CommandExt::process_group(&mut command, 0);
        let mut exited = crate::spawn::spawn_blocking(&mut command).unwrap();

        let wait = supervisor.left_to_shutdown(exited.id());
        let waited = tokio::time::timeout(Duration::from_secs(30), wait).await;

        assert!(!ProcessGroup::orphan(exited.id()).unwrap().is_gone());
        exited.wait().unwrap();
        waited.expect("it does nothing anymore");
    }

    /// The time only passes while the wait sleeps.
    #[tokio::test(start_paused = true)]
    async fn a_leader_is_waited_for_while_another_process_is_in_its_group() {
        let start = |group: u32| {
            let mut command = std::process::Command::new("sh");
            command.args(["-c", &format!("exec {}", run_until_stopped())]);
            std::os::unix::process::CommandExt::process_group(&mut command, group.cast_signed());
            crate::spawn::spawn_blocking(&mut command).unwrap()
        };
        let mut leader = start(0);
        let _cleanup = KillGroup(leader.id());
        let group = ProcessGroup::orphan(leader.id()).unwrap();
        let waited = async || {
            let start = tokio::time::Instant::now();
            group.until_leader_is_alone().await;
            start.elapsed()
        };

        assert_eq!(waited().await, Duration::ZERO, "nobody else is there");
        let mut other = start(leader.id());
        let limit = waited().await;
        assert!(limit >= GRACE && limit < 2 * GRACE, "{limit:?}");
        other.kill().unwrap();
        other.wait().unwrap();
        assert_eq!(waited().await, Duration::ZERO, "the other one has ended");
        leader.kill().unwrap();
        leader.wait().unwrap();
    }

    /// The runtime of the daemon has one thread, as that of this test.
    #[tokio::test]
    async fn what_runs_is_listed_without_holding_up_the_daemon() {
        let group = ProcessGroup::orphan(i32::MAX.unsigned_abs()).unwrap();
        let (goes_on, waits) = std::sync::mpsc::channel();
        let waits = Arc::new(Mutex::new(waits));
        let list = move || {
            let waited = waits.lock().unwrap().recv_timeout(Duration::from_secs(10));
            waited.map(|()| Vec::new()).map_err(io::Error::other)
        };

        let wait = group.until_alone_in(list);
        let (alone, ()) = tokio::join!(tokio::time::timeout(Duration::from_secs(5), wait), async {
            goes_on.send(()).unwrap();
        });

        alone.expect("the list only waits for what else the daemon does");
    }

    /// The time passes here, because it stands still while another thread is waited for.
    #[tokio::test]
    async fn a_list_that_hangs_is_waited_for_only_until_the_limit() {
        let group = ProcessGroup::orphan(i32::MAX.unsigned_abs()).unwrap();
        let (ends, waits) = std::sync::mpsc::channel::<()>();
        let waits = Arc::new(Mutex::new(waits));
        let hangs = move || {
            let _ = waits.lock().unwrap().recv_timeout(LONG);
            Ok(Vec::new())
        };
        let start = Instant::now();

        group
            .until_alone_within(Duration::from_millis(50), hangs)
            .await;

        assert!(start.elapsed() < LONG / 2);
        drop(ends);
    }

    /// A process can have left the group since somebody listed it.
    #[tokio::test]
    async fn only_what_a_group_of_an_earlier_daemon_still_reaches_is_killed_with_it() {
        let supervisor = Supervisor::new();
        let start = || KillGroup(supervisor.spawn(endless_command(), None).unwrap().pgid);
        let (group, other) = (start(), start());
        let orphan = ProcessGroup::orphan(group.0).unwrap();
        // No process has an ID as high as this.
        let gone = i32::MAX.unsigned_abs();

        orphan.kill_groups_of([other.0, gone, group.0].into_iter());

        wait_until(LONG, || {
            let left = live_processes_in_group(group.0);
            left.is_empty().then_some(()).ok_or("it is not killed yet")
        });
        assert_eq!(live_processes_in_group(other.0), [other.0]);
    }

    /// A process that has exited stays in its group until somebody asks for its end.
    #[tokio::test(start_paused = true)]
    async fn a_group_that_stays_after_sigkill_is_waited_for_only_until_the_limit() {
        let mut command = std::process::Command::new("true");
        std::os::unix::process::CommandExt::process_group(&mut command, 0);
        let mut exited = crate::spawn::spawn_blocking(&mut command).unwrap();
        let start = tokio::time::Instant::now();

        let group = ProcessGroup::orphan(exited.id()).unwrap();
        let killed = kill_within(vec![group], LONG).await;

        exited.wait().unwrap();
        killed.unwrap_err();
        assert_eq!(start.elapsed(), LONG);
    }

    /// The computer can shut down and end the processes itself, before the supervisor does.
    #[tokio::test]
    async fn what_ends_before_the_shutdown_signals_it_was_ended_by_the_shutdown_too() {
        let supervisor = Supervisor::new();
        let pgid = supervisor.spawn(endless_command(), None).unwrap().pgid;
        let _cleanup = KillGroup(pgid);
        assert!(!supervisor.is_stopping());

        let first = async {
            assert!(supervisor.is_stopping());
            assert!(supervisor.spawn(endless_command(), None).is_err());
            assert_eq!(live_processes_in_group(pgid), [pgid]);
        };
        supervisor.shutdown_after(first).await.unwrap();

        assert_eq!(live_processes_in_group(pgid), Vec::<u32>::new());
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
        let pipe = home.path().join("pipe");
        let (group, _spawned) = ProcessGroup::spawn(command, None, &pipe).unwrap();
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
