//! Stopping what a task left running, before its worktree goes.
//!
//! A process is of a task if a step named it when it ended and it still has the same ID and
//! start time, or if its environment names the task and its worktree. It is stopped only if it
//! also works in the worktree or in the directory for the temporary files of the task. A server
//! that is shared by everything of the user, such as that of sccache or the daemon of Gradle,
//! has the environment of the task that happened to start it, and works elsewhere. While such a
//! process goes on, it needs the directory for the temporary files of the task, which is its
//! `TMPDIR`. The details are in `docs/platform-behavior.md`, section 19.

use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use rustix::process::{Pid, Signal, kill_process};
use tokio::time::{Instant, sleep};

#[cfg(not(target_os = "linux"))]
use super::macos::{running, working_dirs};
use crate::Error;
use crate::system::files::canonical;
use crate::system::supervisor::{GRACE, KILL_DEADLINE};
use crate::system::task_dir::Whose;
use nook_protocol::event::LeftProcess;
use nook_protocol::task::Task;

/// How often is looked whether the processes are gone. Looking takes some milliseconds.
const POLL: Duration = Duration::from_millis(50);

/// How often is asked where a process works if the system does not say so. Linux does not for a
/// moment while the process starts another program with `exec`.
const ASK_LIMIT: usize = 3;

/// What stands between two variables in the environment of a [`Running`].
const SEPARATOR: char = if cfg!(target_os = "linux") { '\0' } else { ' ' };

/// A process that runs now.
pub(super) struct Running {
    pub(super) process: LeftProcess,
    /// Its environment as far as the system shows it, or nothing. macOS shows none for its own
    /// programs, and no system shows that of another user. That of any process can be missing for
    /// a moment, while it starts another program with `exec` or is ending.
    pub(super) environment: String,
}

/// A process that got a signal from [`Owner::stop`].
struct Told {
    process: LeftProcess,
    /// The last signal, which is SIGTERM first and then SIGKILL.
    signal: Signal,
    at: Instant,
}

/// How long a process has to end.
#[derive(Clone, Copy)]
struct Limits {
    /// After SIGTERM.
    grace: Duration,
    /// After SIGKILL.
    kill: Duration,
}

const LIMITS: Limits = Limits {
    grace: GRACE,
    kill: KILL_DEADLINE,
};

/// The task or the trial whose processes are looked for.
#[derive(Debug, Clone)]
pub(crate) struct Owner {
    /// Its `NOOK_TASK_ID`.
    id: u64,
    worktree: PathBuf,
    /// The directories that are only for the task, without links in their paths.
    places: [PathBuf; 2],
    /// What its steps have named when they ended.
    named: Vec<LeftProcess>,
}

/// Stops every process that provably belongs to `task` and works in its worktree or in
/// `temporary`, the directory for its temporary files, and waits until they are gone. The others
/// that belong to it may serve somebody else by now, so they go on, and the log names them. So
/// does one of which the system does not say where it works. Returns those that go on.
///
/// Must be called when no step of the task runs. They have `named` these when they ended.
///
/// # Errors
///
/// Fails if the processes cannot be listed, or if one still runs at the end.
pub(crate) async fn stop(
    task: &Task,
    temporary: &Path,
    named: Vec<LeftProcess>,
) -> Result<Vec<LeftProcess>, Error> {
    let owner = Owner::new(task.id.into(), &task.worktree, temporary, named);
    owner.stop_all().await
}

/// Logs what still works in the worktree of `task`, which goes. That does not prove that it
/// belongs to the task, because it can be the shell of a person, so it is not stopped.
pub(crate) async fn log_who_works_in(task: &Task) {
    match working_in(&canonical(&task.worktree)).await {
        Ok(ids) if ids.is_empty() => {}
        Ok(ids) => tracing::info!(task = %task.id, ?ids, "these work in the worktree that goes"),
        Err(error) => tracing::warn!(%error, "could not find what works in the worktree"),
    }
}

/// The IDs of the processes whose working directory is `dir` or below it.
async fn working_in(dir: &Path) -> io::Result<Vec<u32>> {
    let running = running().await?.into_iter();
    let ids = running.map(|running| running.process.pid).collect();
    let dirs = working_dirs(ids).await?.into_iter();
    let inside = dirs.filter(|(_, works_in)| works_in.starts_with(dir));
    Ok(inside.map(|(id, _)| id).collect())
}

/// Whether both are the same process, and not another one that got its ID later. The command
/// does not count, because a process can change it.
pub(crate) fn is_same(one: &LeftProcess, other: &LeftProcess) -> bool {
    one.pid == other.pid && one.started.is_some() && one.started == other.started
}

/// Waits before the processes are listed again, which has failed with `error`. That can last a
/// moment, such as while too many files are open. Fails with `error` if none of `told` has time
/// left to end, also if nothing was told yet.
async fn look_again(error: io::Error, told: &[Told], limits: Limits) -> io::Result<()> {
    let Limits { grace, kill } = limits;
    if !told.iter().any(|told| told.at.elapsed() < grace + kill) {
        return Err(error);
    }
    sleep(POLL).await;
    Ok(())
}

impl Owner {
    /// The owner of `worktree` and of the directory `temporary`, whose steps have `named` these
    /// processes when they ended.
    pub(crate) fn new(
        whose: Whose,
        worktree: &Path,
        temporary: &Path,
        named: Vec<LeftProcess>,
    ) -> Self {
        Self {
            id: whose.number(),
            worktree: worktree.to_owned(),
            places: [worktree, temporary].map(canonical),
            named,
        }
    }

    /// Whether it is known when each process that was named has started.
    pub(crate) fn knows_starts(&self) -> bool {
        self.named.iter().all(|named| named.started.is_some())
    }

    /// Whether a process that runs now provably belongs to this owner, wherever it works.
    pub(crate) async fn has_any(&self) -> io::Result<bool> {
        Ok(running().await?.iter().any(|running| self.owns(running)))
    }

    /// Does what [`stop`] says for this owner.
    pub(crate) async fn stop_all(&self) -> Result<Vec<LeftProcess>, Error> {
        let failed =
            |error| Error::failed(format!("could not stop what task {} left", self.id), error);
        let going_on = self.stop(LIMITS, running, working_dirs).await;
        let going_on = going_on.map_err(failed)?;
        for LeftProcess { pid, command, .. } in &going_on {
            tracing::info!(
                task = self.id,
                pid,
                command,
                "the task started this, but it works elsewhere, or the system does not say where, \
                 so it goes on"
            );
        }
        Ok(going_on)
    }

    /// Asks the processes that work in the places of the task to end, and kills each one that
    /// still runs after the time in `limits`. Returns the others that belong to the task, which
    /// go on.
    ///
    /// A process can start while others are ending. It is asked too, unless so much time has
    /// passed since the first signal that this has to end. The time before does not count, because
    /// it can take longer to find the processes than they have to end. Whatever was asked is
    /// killed before this gives up. Only if the processes cannot be listed for all that time, it
    /// is not, because its ID can be that of another process by then.
    ///
    /// Each process can also have ended before it is asked, while new ones start, such as those
    /// of a loop. This then gives up after pauses that are as long in all. How long the looks
    /// take does not count here either.
    ///
    /// `running` says what runs, and `working_dirs` where the processes with some IDs work. The
    /// latter is asked about each one when it is first seen, and once more before it is killed,
    /// because a daemon starts where its parent works and goes elsewhere a moment later. Not more
    /// often, because it can take long.
    async fn stop(
        &self,
        limits: Limits,
        running: impl AsyncFn() -> io::Result<Vec<Running>>,
        working_dirs: impl AsyncFn(Vec<u32>) -> io::Result<HashMap<u32, PathBuf>>,
    ) -> io::Result<Vec<LeftProcess>> {
        let Limits { grace, kill } = limits;
        let mut first_signal: Option<Instant> = None;
        let mut paused = Duration::ZERO;
        let mut seen = Vec::new();
        let mut told: Vec<Told> = Vec::new();
        loop {
            let found = self.processes(&mut seen, &running, &working_dirs).await;
            let (here, elsewhere) = match found {
                Ok(found) => found,
                Err(error) => {
                    look_again(error, &told, limits).await?;
                    continue;
                }
            };
            if here.is_empty() {
                return Ok(elsewhere);
            }
            let is_late = first_signal.is_some_and(|at| at.elapsed() >= grace + kill);
            let next = |process: &LeftProcess| {
                let Some(told) = told.iter().find(|told| is_same(&told.process, process)) else {
                    return (!is_late).then_some(Signal::TERM);
                };
                let is_due = told.signal == Signal::TERM && told.at.elapsed() >= grace;
                is_due.then_some(Signal::KILL)
            };
            let due = here
                .iter()
                .filter_map(|process| Some((process, next(process)?)));
            let due: Vec<_> = due.collect();
            let is_waited_for = |told: &Told| {
                let has_time = told.signal == Signal::TERM || told.at.elapsed() < kill;
                has_time && here.iter().any(|here| is_same(here, &told.process))
            };
            if is_late && !told.iter().any(is_waited_for) {
                return Err(io::Error::other("a process did not end"));
            }
            if due.is_empty() {
                sleep(POLL).await;
                continue;
            }
            let to_kill = due.iter().filter(|(_, signal)| *signal == Signal::KILL);
            let to_kill: Vec<u32> = to_kill.map(|(process, _)| process.pid).collect();
            if !to_kill.is_empty() {
                self.ask_again(&mut seen, to_kill, &working_dirs).await;
            }
            // To ask where they work can have taken long, and another process can have got the ID
            // of one that has ended meanwhile.
            let now = match running().await {
                Ok(now) => now,
                Err(error) => {
                    look_again(error, &told, limits).await?;
                    continue;
                }
            };
            let mut is_told = false;
            for (process, signal) in due {
                let is_here = { seen.iter() }.any(|(it, is_here)| *is_here && is_same(it, process));
                if !is_here || !now.iter().any(|now| is_same(&now.process, process)) {
                    continue;
                }
                let LeftProcess { pid, command, .. } = process;
                tracing::info!(
                    task = self.id,
                    pid,
                    command,
                    ?signal,
                    "stopping what is left"
                );
                // It can have ended just now.
                let _ = Pid::from_raw(pid.cast_signed()).map(|pid| kill_process(pid, signal));
                let at = Instant::now();
                first_signal.get_or_insert(at);
                told.retain(|told| !is_same(&told.process, process));
                told.push(Told {
                    process: process.clone(),
                    signal,
                    at,
                });
                is_told = true;
            }
            if is_told {
                continue;
            }
            if first_signal.is_none() && paused >= grace + kill {
                return Err(io::Error::other(
                    "new processes started all the time, and each ended before it could be stopped",
                ));
            }
            sleep(POLL).await;
            paused += POLL;
        }
    }

    /// The processes of the task that run now: those that work in its places, and the others,
    /// also if the system does not say where one works. `seen` has those about which
    /// `working_dirs` was asked, and whether they work in the places. They stay processes of the
    /// task until they have ended, also if their environment does not say so any more.
    async fn processes(
        &self,
        seen: &mut Vec<(LeftProcess, bool)>,
        running: impl AsyncFn() -> io::Result<Vec<Running>>,
        working_dirs: impl AsyncFn(Vec<u32>) -> io::Result<HashMap<u32, PathBuf>>,
    ) -> io::Result<(Vec<LeftProcess>, Vec<LeftProcess>)> {
        let running = running().await?.into_iter();
        let was_seen =
            |process: &LeftProcess| seen.iter().any(|(earlier, _)| is_same(earlier, process));
        let own = running.filter(|running| was_seen(&running.process) || self.owns(running));
        // An agent can start another daemon, but this one never stops itself.
        let others = own.filter(|running| running.process.pid != std::process::id());
        let others: Vec<_> = others.map(|running| running.process).collect();
        let mut new = others.clone();
        new.retain(|process| !was_seen(process));
        if !new.is_empty() {
            let ids = new.iter().map(|process| process.pid).collect();
            let here = self.which_are_here(ids, working_dirs).await;
            seen.extend(new.into_iter().map(|process| {
                let is_here = here.get(&process.pid).copied().unwrap_or(false);
                (process, is_here)
            }));
        }
        let mut here = seen.clone();
        here.retain(|(_, is_here)| *is_here);
        let is_here = |process: &LeftProcess| here.iter().any(|(it, _)| is_same(it, process));
        Ok(others.into_iter().partition(is_here))
    }

    /// Asks once more where those of `seen` with these `ids` work. The earlier answer stays if
    /// there is none now, because a process that is ending works nowhere.
    async fn ask_again(
        &self,
        seen: &mut [(LeftProcess, bool)],
        ids: Vec<u32>,
        working_dirs: impl AsyncFn(Vec<u32>) -> io::Result<HashMap<u32, PathBuf>>,
    ) {
        let here = self.which_are_here(ids, working_dirs).await;
        for (process, is_here) in seen {
            if let Some(now) = here.get(&process.pid) {
                *is_here = *now;
            }
        }
    }

    /// Whether each process in `ids` works in the places of the task, by its ID, without those
    /// of which the system does not say where they work, also when it is asked again.
    async fn which_are_here(
        &self,
        mut ids: Vec<u32>,
        working_dirs: impl AsyncFn(Vec<u32>) -> io::Result<HashMap<u32, PathBuf>>,
    ) -> HashMap<u32, bool> {
        let mut dirs = HashMap::new();
        for number in 1..=ASK_LIMIT {
            match working_dirs(ids.clone()).await {
                Ok(found) => dirs.extend(found),
                Err(error) => {
                    // It can have taken long, so it is not asked again.
                    tracing::warn!(task = self.id, %error, "could not find where processes work");
                    break;
                }
            }
            ids.retain(|id| !dirs.contains_key(id));
            if ids.is_empty() || number == ASK_LIMIT {
                break;
            }
            sleep(POLL).await;
        }
        let is_here = |dir: &Path| self.places.iter().any(|place| dir.starts_with(place));
        let dirs = dirs.into_iter();
        dirs.map(|(id, dir)| (id, is_here(&dir))).collect()
    }

    /// Whether the process has the ID of a named one, but provably started at another time. So the named
    /// one has ended, and its ID was given out again.
    pub(super) fn is_after_a_named_one(&self, running: &LeftProcess) -> bool {
        self.named.iter().any(|named| {
            let starts = named.started.as_ref().zip(running.started.as_ref());
            named.pid == running.pid && starts.is_some_and(|(named, now)| named != now)
        })
    }

    /// Whether the process provably belongs to this owner.
    pub(super) fn owns(&self, running: &Running) -> bool {
        let Running {
            process,
            environment,
        } = running;
        let is_named = self.named.iter().any(|named| is_same(named, process));
        let has = |name: &str, value: &str| {
            let environment = format!("{SEPARATOR}{environment}{SEPARATOR}");
            environment.contains(&format!("{SEPARATOR}{name}={value}{SEPARATOR}"))
        };
        // A later task can get the path of a worktree that is gone, so the path is not enough.
        is_named
            || self.worktree.to_str().is_some_and(|worktree| {
                has("NOOK_WORKTREE", worktree) && has("NOOK_TASK_ID", &self.id.to_string())
            })
    }
}

/// Every process, without those that have exited.
#[cfg(target_os = "linux")]
pub(super) async fn running() -> io::Result<Vec<Running>> {
    let list = || -> io::Result<Vec<Running>> {
        let ids = crate::system::supervisor::process_ids()?.into_iter();
        let running = ids
            .filter_map(with_environment)
            .map(|(process, environment)| {
                // A process is listed also if this cannot be read, or it would count as ended.
                let environment = environment.unwrap_or_default();
                Running {
                    process,
                    environment,
                }
            });
        Ok(running.collect())
    };
    // On a thread of its own, because a read can hang, and whoever waits has to be able to give up.
    let listed = tokio::task::spawn_blocking(list).await;
    listed.expect("listing the processes does not panic")
}

/// The process `id` with its environment, if that can be read, unless it has exited.
#[cfg(target_os = "linux")]
pub(super) fn with_environment(id: i32) -> Option<(LeftProcess, io::Result<String>)> {
    // First, so that a process that gets the ID now is not taken for the one with this environment.
    let process = super::process(id)?;
    let environment = std::fs::read(format!("/proc/{id}/environ"));
    let environment = environment.map(|it| String::from_utf8_lossy(&it).into_owned());
    Some((process, environment))
}

/// The working directory of each process in `ids` that can be read, by its ID.
#[cfg(target_os = "linux")]
pub(super) async fn working_dirs(ids: Vec<u32>) -> io::Result<HashMap<u32, PathBuf>> {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt as _;

    let dirs = ids.into_iter().filter_map(|id| {
        let dir = std::fs::read_link(format!("/proc/{id}/cwd")).ok()?;
        // Linux adds this if the directory is gone.
        let path = dir.as_os_str().as_bytes();
        let path = path.strip_suffix(b" (deleted)").unwrap_or(path);
        Some((id, PathBuf::from(OsStr::from_bytes(path))))
    });
    Ok(dirs.collect())
}

#[cfg(test)]
mod tests;
