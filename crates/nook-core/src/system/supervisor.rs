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

use std::collections::{HashMap, HashSet};
use std::io::{self, PipeReader};
use std::iter;
use std::path::{Path, PathBuf};
use std::process::ExitStatus;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use pty_process::Pts;
use rustix::io::Errno;
use rustix::process::{Pid, Signal, kill_process_group, test_kill_process_group};
use tokio::process::{Child, Command};
use tokio::sync::{RwLock, RwLockReadGuard, oneshot, watch};
use tokio::task::spawn_blocking;
use tokio::time::{Instant, sleep, timeout};

use crate::Error;
use crate::system::launch::program::Program;
use crate::system::launch::{self, Launch, Output, not_started};
use crate::system::left::Trace;
use crate::system::paths::NookDir;
use crate::system::room::Room;
use crate::system::spawn;

use still_runs::{LIST_INTERVAL, StillRuns, groups_and_sessions};

pub(crate) mod git_group;
mod still_runs;

/// What an agent runs for. The first ones may do less.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Role {
    /// A task, also if a person talks with it.
    Task,
    /// The [lead](crate::run::lead) of a project.
    Lead {
        /// Whether its program asks the person before the commands of
        /// [`ASKS_BEFORE`](crate::run::lead::ASKS_BEFORE).
        asks: bool,
    },
}

/// How long a process group gets to leave after `SIGTERM` before it is sent
/// `SIGKILL`.
pub(crate) const GRACE: Duration = Duration::from_secs(5);

/// How long to wait for a group to be gone after `SIGKILL`.
pub(crate) const KILL_DEADLINE: Duration = Duration::from_secs(5);

/// How long a list of the processes may take before it counts as one that hangs. It takes a few
/// milliseconds, but much longer on a computer that is very busy.
const LONGEST_LIST: Duration = Duration::from_secs(5);

/// The longest that it takes to stop what is left of a session, see [`kill_sessions_within`]: the last
/// list that begins in time, the next one, and another one that confirms it. The pauses between them are
/// too short to count.
const LONGEST_SESSION_STOP: Duration = KILL_DEADLINE.saturating_add(LONGEST_LIST.saturating_mul(3));

/// The longest that it takes to stop a group and what is left of its session, see [`terminate`]. A
/// daemon that stops needs up to 15 seconds more for the rest, and `nook daemon stop` waits for 60. It
/// takes this long only if the processes ignore SIGTERM and SIGKILL and each list takes seconds. A list
/// that hangs ends it. A step that is [not cut off](Supervisor::not_cut_off) comes before that. It takes
/// longer than moments only if a disk hangs.
const LONGEST_STOP: Duration = GRACE
    .saturating_add(KILL_DEADLINE)
    .saturating_add(LONGEST_SESSION_STOP);

/// How long a leader is kept that proves whose its group is, while others are in a group that is being
/// stopped.
///
/// Whoever stops the group usually sends SIGTERM at the same moment as this begins. The leader must not
/// end before the others get SIGKILL: if the daemon died right then, the next one could not prove the
/// group anymore. So this is longer than [`LONGEST_STOP`], with room for a slow machine.
const LEADER_STAYS: Duration = LONGEST_STOP.saturating_add(Duration::from_secs(5));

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
        let is_found = |nook: &&Path| nook.try_exists().unwrap_or(false);
        let nook = nook.filter(is_found).ok_or_else(|| {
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

    /// Waits until the leader is alone in the group. If the group `is_stopped`, this does not take
    /// longer than [`LEADER_STAYS`], and the group is killed by then. If not, nobody ends a process that
    /// what ran in the group has left there, so this takes at most [`GRACE`]. Sends no signal.
    pub(crate) async fn until_leader_is_alone(&self, is_stopped: bool) {
        let limit = if is_stopped { LEADER_STAYS } else { GRACE };
        self.until_alone_within(limit, process_ids).await;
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
            sleep(LIST_INTERVAL).await;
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

/// Whether a process of the group `pgid`, which can be that of an earlier daemon, may still do
/// something. One that has exited cannot, although it stays in the group until its parent reaps it.
/// This lists the processes, so it has to be called where it may block.
pub(crate) fn may_run(pgid: u32) -> bool {
    let is_listed = || {
        // If nobody knows, it can be there.
        groups_and_sessions().map_or(true, |ids| ids.contains(&pgid.cast_signed()))
    };
    // One list is no proof, see `StillRuns::until_none_of`.
    ProcessGroup::orphan(pgid).is_some_and(|group| !group.is_gone())
        && iter::repeat_with(is_listed)
            .take(2)
            .any(|is_listed| is_listed)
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
    let sessions = led_by(&groups);
    let groups = terminate_groups(groups, grace).await;
    let sessions = kill_sessions(sessions).await;
    groups.and(sessions)
}

/// The sessions that the leaders of `groups` may lead.
fn led_by<'a>(groups: impl IntoIterator<Item = &'a ProcessGroup>) -> Vec<Pid> {
    let leaders = { groups.into_iter() }.filter(|group| group.may_lead_session);
    leaders.map(|group| group.pgid).collect()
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

/// Does what [`kill_sessions_within`] says, within [`KILL_DEADLINE`], with lists that may take
/// [`LONGEST_LIST`].
///
/// # Errors
///
/// The errors of [`kill_sessions_within`].
async fn kill_sessions(sessions: Vec<Pid>) -> Result<(), Error> {
    kill_sessions_within(sessions, KILL_DEADLINE, LONGEST_LIST, groups_in).await
}

/// Sends `SIGKILL` to every process group of `sessions`, which the IDs of their
/// leaders name, until no process is left in them. `list` finds these groups. That can take long, or
/// hang, so it runs on another thread. One list without any is no proof, as for [`StillRuns`].
///
/// A list that is only slow is no reason to fail. So the `limit` is for the processes, and each list may
/// take `longest_list`. What a list finds that began before the limit has just got its signal, and the
/// next one says what came of that. One without any always gets the other one that confirms it.
///
/// # Errors
///
/// Fails if a list that began after `limit` still finds a process or fails, or if a list hangs.
async fn kill_sessions_within(
    sessions: Vec<Pid>,
    limit: Duration,
    longest_list: Duration,
    list: impl Fn(&[Pid]) -> io::Result<Vec<ProcessGroup>> + Clone + Send + 'static,
) -> Result<(), Error> {
    if sessions.is_empty() {
        return Ok(());
    }
    let deadline = Instant::now() + limit;
    let mut was_empty = false;
    loop {
        let is_late = Instant::now() >= deadline;
        let (sessions, list) = (sessions.clone(), list.clone());
        let listed = timeout(longest_list, spawn_blocking(move || list(&sessions))).await;
        let listed = listed.map_err(|_| Error::other("could not list the processes in time"))?;
        let listed = listed.expect("listing the processes does not panic");
        let is_empty = listed.as_ref().is_ok_and(Vec::is_empty);
        let (left, pause) = match listed {
            Ok(_) if is_empty && was_empty => return Ok(()),
            Ok(_) if is_empty => (None, POLL_INTERVAL),
            Ok(groups) => {
                for group in &groups {
                    group.send(Signal::KILL);
                }
                (Some(survived(&groups)), POLL_INTERVAL)
            }
            // The next list can work, for example once fewer files are open.
            Err(error) => {
                let failed = Error::failed("could not list the processes", error);
                (Some(failed), LIST_INTERVAL)
            }
        };
        if let Some(left) = left.filter(|_| is_late) {
            return Err(left);
        }
        was_empty = is_empty;
        sleep(pause).await;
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
    let parents = {
        let mut parents = HashMap::new();
        for entry in std::fs::read_dir("/proc")? {
            let entry = entry?;
            let Some(id) = entry.file_name().to_str().and_then(|id| id.parse().ok()) else {
                continue;
            };
            let stat = unless_ended(std::fs::read(entry.path().join("stat")))?;
            if let Some(parent) = stat.and_then(|stat| parent_in(&stat)) {
                parents.insert(id, parent);
            }
        }
        parents
    };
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

/// What was `read` from the file of a process in `/proc` on Linux, or `None` if the process has ended,
/// or if this user may not read it.
///
/// # Errors
///
/// Fails if it could not be read for any other reason, such as too many open files. The process can
/// run then, so a list without it would be wrong.
#[cfg(any(target_os = "linux", test))]
fn unless_ended(read: io::Result<Vec<u8>>) -> io::Result<Option<Vec<u8>>> {
    match read {
        Ok(stat) => Ok(Some(stat)),
        Err(error) => match Errno::from_io_error(&error) {
            Some(Errno::NOENT | Errno::SRCH | Errno::ACCESS | Errno::PERM) => Ok(None),
            _ => Err(error),
        },
    }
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
    agents: Mutex<Vec<(u32, Role)>>,
    /// Holds `true` once the shutdown has begun.
    stopping: watch::Sender<bool>,
    /// Read by each step that the shutdown [waits for](Self::not_cut_off), and written by that.
    uncut: RwLock<()>,
    /// What tells whether the shutdown still has something to stop.
    still_runs: StillRuns,
    /// Whether there is room for what is to start.
    room: Room,
    /// The program in which a step [waits](launch), or `None` if its path is not known.
    nook: Option<Program>,
    /// The name that the pipe of each step has until it is open, see [`spawn::spawn_leader`].
    pipe: PathBuf,
    /// How many failures of automatic retries have
    /// [waited](crate::run::check::with_daemon::stopped_too) for the shutdown.
    #[cfg(test)]
    pub(crate) waited_for: watch::Sender<usize>,
}

impl Default for Supervisor {
    fn default() -> Self {
        Self::new()
    }
}

impl Supervisor {
    /// A supervisor that has started nothing. A [`Daemon`](crate::service::daemon::Daemon) has one;
    /// tests and callers that run without a daemon can make their own.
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

    #[expect(
        clippy::disallowed_methods,
        reason = "a caller without a daemon ends before its directory for temporary files goes"
    )]
    fn with(nook: Option<Program>) -> Self {
        Self {
            state: Arc::new(Mutex::new(State::Accepting(Vec::new()))),
            agents: Mutex::default(),
            stopping: watch::Sender::new(false),
            uncut: RwLock::default(),
            still_runs: StillRuns::default(),
            room: Room::default(),
            nook,
            pipe: std::env::temp_dir().join(format!("nook-{}.pipe", std::process::id())),
            #[cfg(test)]
            waited_for: watch::Sender::new(0),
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

    fn lock_agents(&self) -> MutexGuard<'_, Vec<(u32, Role)>> {
        self.agents.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The process groups of the agents that run now, each with what it is. Its ID is that of its leader.
    pub(crate) fn agents(&self) -> Vec<(i32, Role)> {
        let agents = self.lock_agents();
        let agents = agents.iter().map(|&(id, role)| (id.cast_signed(), role));
        agents.collect()
    }

    /// Like [`Supervisor::spawn`], for a step of a task. The process [waits](launch) until the
    /// returned [`Launch`] lets it go. Only then it becomes `command`, with the environment that is
    /// set for it and nothing else.
    ///
    /// If it is an `agent`, it is one of [`Supervisor::agents`] until it is stopped.
    pub(crate) fn launch(
        &self,
        command: &Command,
        output: Output,
        agent: Option<Role>,
    ) -> Result<(Spawned, Launch), Error> {
        let start = || {
            // Right before it is started, because another file can be there at any time.
            let nook = self.nook.as_ref().map(Program::path);
            ProcessGroup::launch(nook, command, output, &self.pipe)
        };
        let (spawned, launch) = self.start(start)?;
        if let Some(role) = agent {
            // It cannot ask for something before it is known, because it still waits.
            self.lock_agents().push((spawned.pgid, role));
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
        let groups = match &mut *state {
            State::Accepting(groups) if !self.is_stopping() => groups,
            _ => return Err(Error::daemon_stopping()),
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
    /// session cannot be found. Shutdown then tries again if the group still has one.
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
        self.lock_agents().retain(|&(id, _)| id != pgid);
        Ok(())
    }

    /// Waits until no process of the groups `pgids`, or of the sessions that their leaders led, can do
    /// anything anymore. A shutdown has taken them over from [`Supervisor::stop`]. If it cannot stop
    /// them, or nobody can find out whether it did, this never completes. Without a shutdown, it does
    /// at once.
    pub(crate) async fn left_to_shutdown(&self, pgids: &[u32]) {
        self.left_to_shutdown_in(pgids, groups_and_sessions).await;
    }

    /// Does what [`left_to_shutdown`](Self::left_to_shutdown) says, with what `list` returns.
    async fn left_to_shutdown_in(
        &self,
        pgids: &[u32],
        list: impl Fn() -> io::Result<HashSet<i32>> + Clone + Send + 'static,
    ) {
        let groups = pgids.iter().filter_map(|&pgid| ProcessGroup::orphan(pgid));
        let ids: Vec<_> = groups.map(|group| group.pgid.as_raw_pid()).collect();
        if self.is_stopping() {
            self.still_runs.until_none_of(&ids, list).await;
        }
    }

    /// Whether the shutdown has begun. It is set before the first
    /// process is signaled, so a process that the shutdown ended is always seen
    /// as such.
    pub(crate) fn is_stopping(&self) -> bool {
        *self.stopping.borrow()
    }

    /// Completes when [`Supervisor::shutdown`] begins, also if it already has.
    pub(crate) async fn stopping(&self) {
        let mut stopping = self.stopping.subscribe();
        let begun = stopping.wait_for(|&yes| yes).await;
        begun.expect("the supervisor keeps the sender");
    }

    /// Lets the shutdown stop no process until what this returns is dropped, for a short step that must
    /// not end in the middle. One that runs already can start further processes in its group meanwhile.
    pub(crate) async fn not_cut_off(&self) -> RwLockReadGuard<'_, ()> {
        self.uncut.read().await
    }

    /// Stops accepting new processes, then terminates every process group
    /// started so far. Between the two, it waits for the steps that are [not cut
    /// off](Self::not_cut_off). A second call finds nothing left to stop.
    ///
    /// # Errors
    ///
    /// Fails if a group still has a process after `SIGKILL`, or the processes of a session cannot be
    /// found.
    pub async fn shutdown(&self) -> Result<(), Error> {
        self.shutdown_after(async {}).await
    }

    /// Like [`shutdown`](Self::shutdown), and waits for `first` between the two: no group starts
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
        {
            // Whoever starts a group holds it, so that one is known below.
            let _state = self.lock();
            self.stopping.send_replace(true);
        }
        first.await;
        let known = {
            if self.uncut.try_write().is_err() {
                // Whoever stops the daemon looks in the log if that takes long.
                tracing::info!("the shutdown waits until Git has written the files of a merge");
            }
            let _none_goes_on = self.uncut.write().await;
            match std::mem::replace(&mut *self.lock(), State::Stopping) {
                State::Accepting(groups) => groups,
                State::Stopping => Vec::new(),
            }
        };
        let (gone, left): (Vec<_>, Vec<_>) =
            { known.into_iter() }.partition(|known| known.group.is_gone());
        // An agent that has ended by itself since the shutdown began can have left jobs in groups of
        // their own, which nobody else stops. Its own group gets no signal, because its ID can be that
        // of another group by now. The session is safe: as long as a job is left in it, the system
        // gives its ID to nobody else, and without one there is nothing to kill. For the session to be
        // of another program, that one would have to get the ID, lead a session, and end, all in the
        // moment since the agent ended, and the system goes through the other IDs first. If the group
        // `is_over`, the agent can have ended long ago, and whoever stops it deals with its session.
        let sessions = { gone.iter() }.filter(|known| !known.is_over);
        let sessions = led_by(sessions.map(|known| &known.group));
        let groups: Vec<_> = left.into_iter().map(|known| known.group).collect();
        tracing::info!(
            groups = groups.len(),
            sessions = sessions.len(),
            "shutting down"
        );
        // At the same time, so that this takes no longer, and the IDs are used at once.
        let (groups, sessions) = tokio::join!(terminate(groups, GRACE), kill_sessions(sessions));
        groups.and(sessions)?;
        tracing::info!("shutdown complete");
        Ok(())
    }
}

#[cfg(test)]
mod tests;
