//! Whether something of a person goes on in the terminal of a shell.
//!
//! The system says which processes are in the session of the shell, also in the background. What the
//! shell does itself, such as a loop, is no process of its own. But a shell that edits the line lets
//! its terminal hand over each key, and does not let it echo, only while it waits for a command.
//!
//! If there is any doubt, something goes on: a question too many costs less than a lost program.

use std::collections::{HashMap, HashSet};
use std::io;
use std::os::fd::OwnedFd;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::Duration;

use nix::unistd::{Pid, getpgid, getsid};
use rustix::termios::{LocalModes, tcgetattr, tcgetpgrp};
use tokio::sync::OnceCell;
use tokio::task::spawn_blocking;
use tokio::time::{Instant, sleep};

use crate::run::terminal::unread;
use crate::system::supervisor::{names, run_time_if_it_waits};

/// The longest that the first thing that a person types waits for the end of the profile. The
/// profile can itself wait for a line, and nothing shows that.
const LONGEST_PROFILE: Duration = Duration::from_secs(3);

const LOOK_AGAIN: Duration = Duration::from_millis(10);

/// Long enough for the system to count some time of a shell that works.
const SAMPLE: Duration = Duration::from_millis(100);

/// The key that stops the profile of a shell.
const INTERRUPT: &[u8] = b"\x03";

/// Both ends of the terminal of a shell.
#[derive(Debug)]
pub(crate) struct Line {
    pub(crate) of_nook: OwnedFd,
    pub(crate) of_shell: OwnedFd,
}

/// A shell that runs. The ID is that of its session too.
#[derive(Debug)]
struct Open {
    shell: i32,
    line: Line,
}

#[derive(Debug, Default)]
pub(crate) struct AtPrompt {
    /// From the start of the shell until it ends.
    open: Mutex<Option<Arc<Open>>>,
    edits_lines: AtomicBool,
    /// The processes that the profile has started and that still run, such as a helper that draws the
    /// prompt. Nobody waits for the end of these. It is there once something typed gets to the shell.
    of_profile: OnceCell<Mutex<HashSet<i32>>>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Doing {
    /// The shell waits for a command.
    Nothing,
    /// Something else waits for a key or for a secret.
    WaitsForKey,
    Works,
}

impl AtPrompt {
    pub(crate) fn set_shell(&self, pgid: u32, line: Line) {
        let shell = pgid.cast_signed();
        *lock(&self.open) = Some(Arc::new(Open { shell, line }));
    }

    /// Nobody uses a shell that ends. The terminal can close only after this.
    pub(crate) fn set_ending(&self) {
        *lock(&self.open) = None;
    }

    /// Call this before `typed` gets to the shell. The first time, it waits for the end of the
    /// profile, because nothing tells what that starts later from what the person starts.
    pub(crate) async fn before(self: &Arc<Self>, typed: &[u8]) {
        if typed == INTERRUPT {
            return;
        }
        self.of_profile.get_or_init(|| self.after_profile()).await;
    }

    async fn after_profile(self: &Arc<Self>) -> Mutex<HashSet<i32>> {
        let Some(open) = lock(&self.open).clone() else {
            return Mutex::default();
        };
        let begun = Instant::now();
        while !self.profile_is_over(&open).await && begun.elapsed() < LONGEST_PROFILE {
            sleep(LOOK_AGAIN).await;
        }
        let listed = in_background(move || Ok(others_in_session(open.shell)?.into_keys())).await;
        // Without a list, everything counts as started by the person.
        Mutex::new({ listed.into_iter() }.flatten().collect())
    }

    /// Also if it waits for a key of the person: then they have to get through to it.
    async fn profile_is_over(self: &Arc<Self>, open: &Arc<Open>) -> bool {
        let (this, open) = (Arc::clone(self), Arc::clone(open));
        let doing = in_background(move || this.look_at(&open)).await;
        doing.is_some_and(|doing| doing != Doing::Works)
    }

    /// The names of the programs that a person has started. If the shell itself works, it is one of
    /// them. `is_typed` is whether something typed has not got to it yet. Call this where it may
    /// block.
    pub(crate) fn programs(&self, is_typed: bool) -> io::Result<Vec<String>> {
        let Some(open) = lock(&self.open).clone() else {
            return Ok(Vec::new());
        };
        let Some(of_profile) = self.of_profile.get() else {
            return if is_typed {
                open.name()
            } else {
                Ok(Vec::new())
            };
        };
        let mut started = others_in_session(open.shell)?;
        {
            let mut of_profile = lock(of_profile);
            // Its ID can be that of another program later.
            of_profile.retain(|id| started.contains_key(id));
            started.retain(|id, _| !of_profile.contains(id));
        }
        if started.is_empty() && (is_typed || self.shell_works(&open)) {
            return open.name();
        }
        let mut started: Vec<_> = started.into_iter().collect();
        // The oldest one is usually the one that the person knows.
        started.sort_unstable();
        Ok(started.into_iter().map(|(_, name)| name).collect())
    }

    pub(crate) fn shell_name(&self) -> io::Result<Vec<String>> {
        let open = lock(&self.open).clone();
        open.map_or(Ok(Vec::new()), |open| open.name())
    }

    fn shell_works(&self, open: &Open) -> bool {
        match self.look_at(open) {
            Ok(doing) => doing != Doing::Nothing,
            Err(error) => {
                tracing::debug!(%error, "could not find out whether a shell works");
                true
            }
        }
    }

    fn is_of_profile(&self, id: i32) -> bool {
        let of_profile = self.of_profile.get();
        of_profile.is_some_and(|ids| lock(ids).contains(&id))
    }

    fn look_at(&self, open: &Open) -> io::Result<Doing> {
        let (shell, line) = (open.shell, &open.line);
        if unread(&line.of_shell)? > 0 {
            return Ok(Doing::Works);
        }
        let modes = tcgetattr(&line.of_nook)?.local_modes;
        let front = tcgetpgrp(&line.of_nook)?.as_raw_pid();
        let is_in_front = front == shell;
        let is_line = modes.contains(LocalModes::ICANON);
        let echoes = modes.contains(LocalModes::ECHO);
        Ok(match (is_line, echoes) {
            // The profile can start another shell in this one.
            (false, false) if is_in_front || self.is_of_profile(front) => {
                self.edits_lines.store(true, Ordering::SeqCst);
                Doing::Nothing
            }
            (true, true) => {
                // One that edits lines never waits for a command like this.
                let may_wait = is_in_front && !self.edits_lines.load(Ordering::SeqCst);
                if may_wait && is_idle(shell)? {
                    Doing::Nothing
                } else {
                    Doing::Works
                }
            }
            _ => Doing::WaitsForKey,
        })
    }
}

/// The next best thing if the terminal says nothing, such as for `sh`. Without control of its jobs,
/// a shell waits for programs that are in its own group.
fn is_idle(shell: i32) -> io::Result<bool> {
    let before = run_time_if_it_waits(shell)?;
    thread::sleep(SAMPLE);
    let group = |id: i32| getpgid(Some(Pid::from_raw(id))).map(Pid::as_raw);
    let mut others = others_in_session(shell)?.into_keys();
    let has_not_run = before.is_some() && run_time_if_it_waits(shell)? == before;
    Ok(has_not_run && !others.any(|id| group(id) == Ok(shell)))
}

impl Open {
    /// Of the shell. There is none if it has just ended.
    fn name(&self) -> io::Result<Vec<String>> {
        Ok(names()?.remove(&self.shell).into_iter().collect())
    }
}

fn others_in_session(shell: i32) -> io::Result<HashMap<i32, String>> {
    let is_in_it =
        |id: i32| getsid(Some(Pid::from_raw(id))).is_ok_and(|session| session.as_raw() == shell);
    let mut all = names()?;
    all.retain(|id, _| *id != shell && is_in_it(*id));
    Ok(all)
}

/// `None` if it failed, which the log says.
async fn in_background<T: Send + 'static>(
    look: impl FnOnce() -> io::Result<T> + Send + 'static,
) -> Option<T> {
    let looked = spawn_blocking(look).await;
    let looked = looked.expect("a look at a terminal does not panic");
    let failed = |error: &_| tracing::debug!(%error, "could not look into a terminal");
    looked.inspect_err(failed).ok()
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests;
