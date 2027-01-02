//! Starting processes as leaders of their own process groups, and stopping the groups with
//! `SIGTERM`, then `SIGKILL`, see `docs/platform-behavior.md`, sections 1 and 2.
//!
//! An interactive agent leads a session too (sections 7 and 8). A shell with job control that it
//! starts puts its jobs in groups of their own, so after the group, every other group of the
//! session is killed.

use std::collections::{HashMap, HashSet};
use std::ffi::OsStr;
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
pub(crate) mod hang_up;
mod still_runs;

/// What an agent runs for. The first ones may do less.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Role {
    Task,
    /// The [lead](crate::run::lead) of a project.
    Lead {
        /// Whether its program asks the person before the commands of
        /// [`ASKS_BEFORE`](crate::run::lead::ASKS_BEFORE).
        asks: bool,
    },
}

/// The time between `SIGTERM` and `SIGKILL`.
pub(crate) const GRACE: Duration = Duration::from_secs(5);

pub(crate) const KILL_DEADLINE: Duration = Duration::from_secs(5);

/// A list of the processes that takes longer counts as one that hangs. It takes a few milliseconds,
/// but much longer on a very busy computer.
const LONGEST_LIST: Duration = Duration::from_secs(5);

/// The longest that [`kill_sessions_within`] takes: the last list that begins in time, the next
/// one, and another one that confirms it.
const LONGEST_SESSION_STOP: Duration = KILL_DEADLINE.saturating_add(LONGEST_LIST.saturating_mul(3));

/// The longest that [`terminate`] takes. A daemon that stops needs up to 15 seconds more for the
/// rest, and `nook daemon stop` waits for 60. A step that is [not cut off](Supervisor::not_cut_off)
/// comes before that.
const LONGEST_STOP: Duration = GRACE
    .saturating_add(KILL_DEADLINE)
    .saturating_add(LONGEST_SESSION_STOP);

/// How long a leader is kept that proves whose its group is, while the group is being stopped. It
/// must not end before the others get SIGKILL: if the daemon died right then, the next one could
/// not prove the group anymore. So this is longer than [`LONGEST_STOP`].
const LEADER_STAYS: Duration = LONGEST_STOP.saturating_add(Duration::from_secs(5));

const POLL_INTERVAL: Duration = Duration::from_millis(10);

/// One whose leader this daemon started, or one that an earlier daemon left behind.
///
/// A leader that has exited but is not yet reaped still counts, so the task that waits for it (see
/// [`ProcessGroup::lead`]) must get to run before the group can be gone.
#[derive(Debug, Clone)]
pub(crate) struct ProcessGroup {
    pgid: Pid,
    /// If its leader leads a session, the other groups of that are stopped too.
    may_lead_session: bool,
}

#[derive(Debug)]
pub struct Spawned {
    pub pgid: u32,
    exit: oneshot::Receiver<io::Result<ExitStatus>>,
    /// What tells whether something that it started still runs.
    pub(crate) trace: Option<Trace>,
}

impl Spawned {
    /// Waits until the process exits, not for processes it left in the group.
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
    /// With a `terminal`, the process leads a session as well, and the terminal is its standard
    /// input, output, and error. Without one, its input is closed.
    ///
    /// A task reaps the leader as soon as it exits, whether or not anyone waits on the returned
    /// [`Spawned`]. For `pipe`, see [`spawn::spawn_leader`].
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

    /// The process first waits in the program `nook`, and becomes `command` only once the returned
    /// [`Launch`] lets it go.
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
            let _ = sender.send(child.wait().await);
        });
        let group = Self {
            pgid,
            may_lead_session,
        };
        let pgid = group.id();
        Ok((group, Spawned { pgid, exit, trace }))
    }

    /// The group `pgid` that an earlier daemon started. `None` for an ID that names no process
    /// group.
    ///
    /// No group of nook has the ID 1. To signal it would reach every process of the user, because
    /// `kill` takes -1 for all of them.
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

    pub(crate) fn send(&self, signal: Signal) {
        match kill_process_group(self.pgid, signal) {
            Ok(()) | Err(Errno::SRCH) => {}
            Err(error) => {
                tracing::warn!(pgid = self.id(), ?signal, %error, "could not signal the group");
            }
        }
    }

    pub(crate) fn is_gone(&self) -> bool {
        test_kill_process_group(self.pgid) == Err(Errno::SRCH)
    }

    /// If the group `is_stopped`, this takes at most [`LEADER_STAYS`], and the group is killed by
    /// then. If not, nobody ends what is left in the group, so this takes at most [`GRACE`]. Sends
    /// no signal.
    pub(crate) async fn until_leader_is_alone(&self, is_stopped: bool) {
        let limit = if is_stopped { LEADER_STAYS } else { GRACE };
        self.until_alone_within(limit, process_ids).await;
    }

    async fn until_alone_within(
        &self,
        limit: Duration,
        list: impl Fn() -> io::Result<Vec<i32>> + Clone + Send + 'static,
    ) {
        if timeout(limit, self.until_alone_in(list)).await.is_err() {
            tracing::warn!(pgid = self.id(), "the leader may not be alone in its group");
        }
    }

    /// `list` can take long or hang, so it runs on another thread.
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

    fn has(&self, id: i32) -> bool {
        let group = nix::unistd::getpgid(Some(nix::unistd::Pid::from_raw(id)));
        group.is_ok_and(|group| group.as_raw() == self.pgid.as_raw_pid())
    }

    /// Also true for a process in the session that the leader of the group led.
    pub(crate) fn reaches(&self, id: i32) -> bool {
        let session = nix::unistd::getsid(Some(nix::unistd::Pid::from_raw(id)));
        self.has(id) || session.is_ok_and(|session| session.as_raw() == self.pgid.as_raw_pid())
    }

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

/// Whether a process of the group may still do something. One that has exited cannot, although it
/// stays in the group until it is reaped. Call this where it may block.
pub(crate) fn may_run(pgid: u32) -> bool {
    let is_listed = || {
        // If nobody knows, it can be there.
        groups_and_sessions().map_or(true, |ids| ids.contains(&pgid.cast_signed()))
    };
    // One list is no proof, see `StillRuns::until_gone`.
    ProcessGroup::orphan(pgid).is_some_and(|group| !group.is_gone())
        && iter::repeat_with(is_listed)
            .take(2)
            .any(|is_listed| is_listed)
}

/// For a group whose work can be given up at any time. The log says so if the group is not gone
/// after a [`kill`].
#[derive(Debug)]
pub(crate) struct KillOnDrop(Option<ProcessGroup>);

impl KillOnDrop {
    pub(crate) fn new(group: ProcessGroup) -> Self {
        Self(Some(group))
    }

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

/// `SIGTERM` to every group, [`kill`] for those alive after `grace`, and then [`kill_sessions`] for
/// what is left of the sessions that their leaders led.
pub(crate) async fn terminate(groups: Vec<ProcessGroup>, grace: Duration) -> Result<(), Error> {
    let sessions = led_by(&groups);
    let groups = terminate_groups(groups, grace).await;
    let sessions = kill_sessions(sessions).await;
    groups.and(sessions)
}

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

pub(crate) async fn kill(groups: Vec<ProcessGroup>) -> Result<(), Error> {
    kill_within(groups, KILL_DEADLINE).await
}

/// One `SIGKILL` is not enough: on macOS it can miss a process that is being forked at that moment.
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

async fn kill_sessions(sessions: Vec<Pid>) -> Result<(), Error> {
    kill_sessions_within(sessions, KILL_DEADLINE, LONGEST_LIST, groups_in).await
}

/// Sends `SIGKILL` to every process group of `sessions` until no process is left in them. `list`
/// can take long or hang, so it runs on another thread. One list without any group is no proof, as
/// for [`StillRuns`].
///
/// A list that is only slow is no reason to fail, so the `limit` is for the processes, and each
/// list may take `longest_list`. What a list finds that began before the limit has just got its
/// signal, and the next one says what came of that.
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

fn groups_in(sessions: &[Pid]) -> io::Result<Vec<ProcessGroup>> {
    let mut groups = HashSet::new();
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
        groups.insert(pgid);
    }
    let groups = groups.into_iter().map(|pgid| ProcessGroup {
        pgid,
        may_lead_session: false,
    });
    Ok(groups.collect())
}

pub(crate) fn process_ids() -> io::Result<Vec<i32>> {
    Ok(parents()?.into_keys().collect())
}

/// The ID of every process with that of its parent, on Linux without those that have exited. Such
/// a one keeps its session until it is reaped, which may never happen. On macOS, `getsid` does not
/// find it.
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
    let parents = list(&["-A", "-o", "pid=,ppid="])?;
    #[cfg(not(target_os = "linux"))]
    let parents = { parents.lines() }
        .filter_map(|line| {
            let (id, parent) = line.trim().split_once(' ')?;
            Some((id.parse().ok()?, parent.trim_start().parse().ok()?))
        })
        .collect();
    Ok(parents)
}

/// The ID of every process with its name, as [`parents`] lists them.
pub(crate) fn names() -> io::Result<HashMap<i32, String>> {
    #[cfg(target_os = "linux")]
    let names = {
        let mut names = HashMap::new();
        for id in process_ids()? {
            if let Some(name) = unless_ended(std::fs::read(format!("/proc/{id}/comm")))? {
                names.insert(id, String::from_utf8_lossy(&name).trim().to_owned());
            }
        }
        names
    };
    #[cfg(not(target_os = "linux"))]
    let names = list(&["-A", "-o", "pid=,ucomm="])?;
    #[cfg(not(target_os = "linux"))]
    let names = { names.lines() }
        .filter_map(|line| {
            let (id, name) = line.trim().split_once(' ')?;
            Some((id.parse().ok()?, name.trim().to_owned()))
        })
        .collect();
    Ok(names)
}

/// It differs from an earlier one if the process has run in between. `None` unless it waits for
/// something: one that wants to run can wait long for that on a busy computer, without any time of
/// its own, and one that is stopped may have more to do. Also `None` if the system does not say it.
pub(crate) fn run_time_if_it_waits(id: i32) -> io::Result<Option<String>> {
    #[cfg(target_os = "linux")]
    {
        let read = |file| unless_ended(std::fs::read(format!("/proc/{id}/{file}")));
        let time = read("schedstat")?;
        let waits = read("stat")?.is_some_and(|stat| state_in(&stat).is_some_and(|it| it == "S"));
        Ok(time.filter(|_| waits)).map(|time| time.map(|it| String::from_utf8_lossy(&it).into()))
    }
    #[cfg(not(target_os = "linux"))]
    {
        let mut ps = std::process::Command::new("/bin/ps");
        // It says nothing, and fails, if the process has ended.
        let output = spawn::output(ps.args(["-o", "state=,time=", "-p", &id.to_string()]))?;
        let said = String::from_utf8_lossy(&output.stdout);
        let said = said.trim().split_once(char::is_whitespace);
        // `I` has waited for a longer time.
        let waits = said.filter(|(state, _)| state.starts_with(['S', 'I']));
        Ok(waits.map(|(_, time)| time.trim().to_owned()))
    }
}

/// From `/proc/<id>/stat` on Linux.
#[cfg(target_os = "linux")]
fn state_in(stat: &[u8]) -> Option<&str> {
    after_name(stat)?.split_whitespace().next()
}

/// The state follows the name, which can contain any byte.
#[cfg(any(target_os = "linux", test))]
fn after_name(stat: &[u8]) -> Option<&str> {
    str::from_utf8(stat.rsplit(|&byte| byte == b')').next()?).ok()
}

#[cfg(not(target_os = "linux"))]
fn list(arguments: &[&str]) -> io::Result<String> {
    let mut ps = std::process::Command::new("/bin/ps");
    let output = spawn::output(ps.args(arguments))?;
    if !output.status.success() {
        return Err(io::Error::other(format!("ps failed: {}", output.status)));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// `None` if the process has ended, or if this user may not read its file in `/proc`. Any other
/// failure is an error, because a list without a process that runs would be wrong.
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

/// From `/proc/<id>/stat` on Linux. `None` if the process has exited.
#[cfg(any(target_os = "linux", test))]
fn parent_in(stat: &[u8]) -> Option<i32> {
    let mut fields = after_name(stat)?.split_whitespace();
    match fields.next()? {
        "Z" | "X" => None,
        _ => fields.next()?.parse().ok(),
    }
}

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

#[derive(Debug)]
enum State {
    Accepting(Vec<Known>),
    Stopping,
}

#[derive(Debug)]
struct Known {
    group: ProcessGroup,
    /// Nothing can join a group that is being stopped.
    is_over: bool,
}

// The lock stays valid when a holder panics: it guards a plain list.
fn locked(state: &Mutex<State>) -> MutexGuard<'_, State> {
    state.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Starts processes in groups that a [`Supervisor`] has started already.
#[derive(Debug, Clone)]
pub(crate) struct Joining(Arc<Mutex<State>>);

impl Joining {
    /// The caller may block. A group that is being stopped takes no process anymore, because that
    /// would miss the signal that the others got.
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

    #[cfg(test)]
    pub(crate) fn of(pgid: u32) -> Self {
        let known = Known {
            group: ProcessGroup::orphan(pgid).unwrap(),
            is_over: false,
        };
        Self(Arc::new(Mutex::new(State::Accepting(vec![known]))))
    }
}

#[derive(Debug)]
pub struct Supervisor {
    state: Arc<Mutex<State>>,
    /// The process groups of the agents, also while they are being stopped.
    agents: Mutex<Vec<(u32, Role)>>,
    stopping: watch::Sender<bool>,
    uncut: RwLock<()>,
    still_runs: StillRuns,
    room: Room,
    /// A step [waits](launch) in this program. `None` if its path is not known.
    nook: Option<Program>,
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
    #[must_use]
    pub fn new() -> Self {
        Self::with(launch::program::running().ok().map(Program::at))
    }

    /// The steps also start after another version of `nook` was put in the place of its own.
    pub(crate) fn of_daemon(nook: &NookDir) -> Result<Self, Error> {
        let program = launch::program::of_daemon(nook)?;
        Ok(Self {
            // The `TMPDIR` of whoever started the daemon can go long before the daemon does. Its
            // lock is in this directory, so no other one uses the name.
            pipe: nook.trace_pipe(),
            ..Self::with(Some(program))
        })
    }

    /// For a caller that is not the program `nook`. The steps wait in `nook`, which can be any
    /// program that does what [`launch::wait`] says.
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

    pub(crate) fn joining(&self) -> Joining {
        Joining(Arc::clone(&self.state))
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        locked(&self.state)
    }

    fn lock_agents(&self) -> MutexGuard<'_, Vec<(u32, Role)>> {
        self.agents.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn agents(&self) -> Vec<(i32, Role)> {
        let agents = self.lock_agents();
        let agents = agents.iter().map(|&(id, role)| (id.cast_signed(), role));
        agents.collect()
    }

    /// For a step of a task. The process [waits](launch) until the returned [`Launch`] lets it go.
    /// Only then it becomes `command`, with only the environment that is set for it.
    ///
    /// An `agent` is one of [`Supervisor::agents`] until it is stopped.
    pub(crate) fn launch(
        &self,
        command: &Command,
        output: Output,
        agent: Option<Role>,
    ) -> Result<(Spawned, Launch), Error> {
        let start = || {
            // Looked up right before the start, because another file can be there.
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

    /// Without a `terminal`, the standard input is closed. Must be called inside a Tokio runtime.
    ///
    /// The output of a terminal has to be read until the process has exited, also while it is being
    /// stopped. On macOS, it does not finish its exit before that.
    pub fn spawn(&self, command: Command, terminal: Option<Pts>) -> Result<Spawned, Error> {
        self.start(|| ProcessGroup::spawn(command, terminal, &self.pipe))
    }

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

    /// Waits until no process is left in the group, nor in the session that an interactive agent
    /// led. A group that [`Supervisor::shutdown`] has taken over is left to it. If this fails,
    /// shutdown tries again.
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

    /// Waits until no process of a group that a shutdown has taken over, or of its session, can do
    /// anything anymore. If the shutdown cannot stop it, or nobody can find out whether it did,
    /// this never completes. Without a shutdown, it completes at once.
    pub(crate) async fn left_to_shutdown(&self, pgid: u32) {
        self.left_to_shutdown_in(pgid, groups_and_sessions).await;
    }

    async fn left_to_shutdown_in(
        &self,
        pgid: u32,
        list: impl Fn() -> io::Result<HashSet<i32>> + Clone + Send + 'static,
    ) {
        if self.is_stopping()
            && let Some(group) = ProcessGroup::orphan(pgid)
        {
            let id = group.pgid.as_raw_pid();
            self.still_runs.until_gone(id, list).await;
        }
    }

    /// Set before the first signal, so a process that the shutdown ended is always seen as such.
    pub(crate) fn is_stopping(&self) -> bool {
        *self.stopping.borrow()
    }

    /// Why `process` ended without having run `program`.
    pub(crate) async fn never_ran(&self, process: Spawned, program: &OsStr) -> Error {
        let ended = process.wait().await;
        // The shutdown signals what waits too.
        if self.is_stopping() {
            return Error::daemon_stopping();
        }
        ended.map_or_else(|error| error, |status| launch::never_ran(program, status))
    }

    /// Completes also if [`Supervisor::shutdown`] has already begun.
    pub(crate) async fn stopping(&self) {
        let mut stopping = self.stopping.subscribe();
        let begun = stopping.wait_for(|&yes| yes).await;
        begun.expect("the supervisor keeps the sender");
    }

    /// The shutdown stops no process until the result is dropped, for a short step that must not
    /// end in the middle. One that runs already can start further processes in its group meanwhile.
    pub(crate) async fn not_cut_off(&self) -> RwLockReadGuard<'_, ()> {
        self.uncut.read().await
    }

    /// Accepts no new processes, waits for the steps that are [not cut off](Self::not_cut_off), and
    /// then terminates every process group.
    pub async fn shutdown(&self) -> Result<(), Error> {
        self.shutdown_after(async {}).await
    }

    /// Waits for `first` when no group starts anymore and no process has got a signal yet. One that
    /// ends meanwhile counts as ended by the shutdown, because the system can be stopping
    /// everything of the user at the same time.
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
        // An agent that has ended by itself since the shutdown began can have left jobs in groups
        // of their own, which nobody else stops. Its own group gets no signal, because its ID can
        // be that of another group by now. The session is safe: as long as a job is left in it, the
        // system gives its ID to nobody else, and without one there is nothing to kill. If the
        // group `is_over`, whoever stops it deals with its session.
        let sessions = { gone.iter() }.filter(|known| !known.is_over);
        let sessions = led_by(sessions.map(|known| &known.group));
        let groups: Vec<_> = left.into_iter().map(|known| known.group).collect();
        tracing::info!(
            groups = groups.len(),
            sessions = sessions.len(),
            "shutting down"
        );
        let (groups, sessions) = tokio::join!(terminate(groups, GRACE), kill_sessions(sessions));
        groups.and(sessions)?;
        tracing::info!("shutdown complete");
        Ok(())
    }
}

#[cfg(test)]
mod tests;
