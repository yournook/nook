//! What the agent or the gate of a task that runs is doing now, as far as its output and
//! the operations of the agent tell.
//!
//! These are facts of the running daemon. They change all the time, so they are no
//! events, and nothing of them is written to the event store. A client gets them with
//! the tasks, and a subscription looks for what is new every [`INTERVAL`].
//!
//! The output of an interactive agent goes through the daemon, see
//! [`crate::terminal`]. Everything else writes to its log files on its own, and the
//! time of the last change of a file is when it last printed something. Some agents print
//! only at their end, so the time of the last operation that Nook heard of is kept too, see
//! [`crate::operation`].

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime};

use serde::{Deserialize, Serialize};
use tokio::time::Instant;

use crate::event::unix_millis;
use crate::task_log::{self, LogFiles, Step};
use crate::turn::{WAITS_AFTER, Waiting};

/// How often a subscription looks for what is new.
pub(crate) const INTERVAL: Duration = Duration::from_secs(1);

/// How long there is no sign before a task says so. A build or an answer often takes some
/// seconds without a line.
const QUIET_AFTER: Duration = Duration::from_mins(1);

/// What a user types to leave an agent, which is no message to it.
const FAREWELLS: [&[u8]; 4] = [b"/exit", b"/quit", b"exit", b"quit"];

const ENTER: u8 = b'\r';
const ESCAPE: u8 = 0x1b;

/// What Esc and ctrl+c send, each alone. In the second way, a terminal sends them that tells an agent
/// of every key. There are more ways, and nothing is lost if one of them is not known here.
const BREAKS: [&[u8]; 4] = [b"\x1b", b"\x03", b"\x1b[27u", b"\x1b[99;5u"];

/// What the agent or the gate that runs is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Activity {
    /// When it last printed something, in milliseconds since the epoch, or `None` if it
    /// has printed nothing yet.
    #[serde(rename = "last_output_ms", with = "unix_millis::optional")]
    pub last_output: Option<SystemTime>,
    /// When Nook last heard that an operation of the agent starts or has ended, in
    /// milliseconds since the epoch. It is `None` for an agent that has told of none, for a
    /// gate, and in a conversation, where the screen tells what the agent does.
    #[serde(rename = "last_operation_ms", with = "unix_millis::optional")]
    pub last_operation: Option<SystemTime>,
    /// Whether it is an agent that waits for the user: for the next message, an answer,
    /// or a permission. It is false if that cannot be known.
    pub waits_for_user: bool,
}

impl Activity {
    /// How long ago the last sign was, which is output or an operation, once that is long
    /// enough to say so. An agent that has given no sign at all may print only at its end,
    /// as some do, so its silence says nothing.
    #[must_use]
    pub fn quiet_for(&self, now: SystemTime) -> Option<Duration> {
        let last_sign = self.last_output.max(self.last_operation)?;
        let quiet = now.duration_since(last_sign).ok()?;
        (quiet >= QUIET_AFTER).then_some(quiet)
    }

    /// That of the step that writes to the last log in `logs`, the directory of one run,
    /// if that is the agent or a gate. `last_operation` is that of the agent.
    fn of_logs(logs: &Path, last_operation: Option<SystemTime>) -> Option<Self> {
        let LogFiles {
            step,
            stdout,
            stderr,
        } = task_log::existing(logs).pop()?;
        let printed = |path: &Path| {
            let metadata = path.metadata().ok().filter(|file| file.len() > 0)?;
            metadata.modified().ok()
        };
        (!matches!(step, Step::Setup | Step::Teardown)).then(|| Self {
            last_output: printed(&stdout).max(printed(&stderr)),
            last_operation: last_operation.filter(|_| step == Step::Agent),
            waits_for_user: false,
        })
    }
}

/// Where to look for what a task that is running does. Clones share it, so the run says
/// what there is to look at, and the scheduler looks.
#[derive(Debug, Clone, Default)]
pub struct Watch(Arc<Mutex<Watched>>);

#[derive(Debug, Default)]
struct Watched {
    /// The log directory of the run.
    logs: Option<PathBuf>,
    /// The session of the interactive agent, while it runs.
    session: Option<Session>,
    /// When the agent last told of an operation.
    last_operation: Option<SystemTime>,
    /// Whether the agent waits for Nook, so that it can give no sign.
    waits_for_nook: bool,
}

impl Watch {
    /// Looks at the logs in `logs`, the directory of the run, from now on.
    pub(crate) fn follow(&self, logs: PathBuf) {
        self.watched().logs = Some(logs);
    }

    /// Looks at the session of an interactive agent that is about to start. `has_work` is
    /// whether it has a prompt.
    pub(crate) fn begin_session(&self, has_work: bool) {
        self.watched().session = Some(Session::new(SystemTime::now(), has_work));
    }

    /// Looks at the logs again. Returns whether the user has sent the agent a message.
    pub(crate) fn end_session(&self) -> bool {
        let session = self.watched().session.take();
        session.is_some_and(|session| session.was_told())
    }

    /// Takes in what happened in the session, if there is one.
    pub(crate) fn in_session(&self, happened: impl FnOnce(&mut Session, SystemTime)) {
        if let Some(session) = &mut self.watched().session {
            happened(session, SystemTime::now());
        }
    }

    /// Keeps that the agent told of the start or the end of an operation `at` this time. Another
    /// one that it told of later can come first, because Nook answers several at once.
    pub(crate) fn heard_operation(&self, at: SystemTime) {
        let mut watched = self.watched();
        watched.last_operation = watched.last_operation.max(Some(at));
    }

    /// Keeps whether the agent `waits` for Nook from now on. It is not quiet while it does.
    pub(crate) fn wait_for_nook(&self, waits: bool) {
        let mut watched = self.watched();
        watched.waits_for_nook = waits;
        watched.last_operation = Some(SystemTime::now());
    }

    /// What the agent or the gate does now, or `None` if none has started. Reads the logs.
    pub(crate) fn activity(&self) -> Option<Activity> {
        let (logs, last_operation) = {
            let watched = self.watched();
            if let Some(session) = &watched.session {
                return Some(session.activity(SystemTime::now()));
            }
            let now = watched.waits_for_nook.then(SystemTime::now);
            (watched.logs.clone(), now.or(watched.last_operation))
        };
        Activity::of_logs(&logs?, last_operation)
    }

    fn watched(&self) -> MutexGuard<'_, Watched> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// What happened in the session of an interactive agent.
#[derive(Debug)]
pub(crate) struct Session {
    waiting: Waiting,
    last_output: Option<SystemTime>,
    typed: Typed,
    /// Whether the agent has said that it needs the answer to a question, and nothing has shown since
    /// that this is over.
    asks: bool,
    /// When the agent last said or printed something, or a client sent something.
    ///
    /// The clock of an [`Instant`] stands still while the machine sleeps: it is `CLOCK_MONOTONIC` on
    /// Linux and `CLOCK_UPTIME_RAW` on macOS. A `SystemTime` goes on, so that everything would have
    /// rested for long right after the machine wakes.
    stirred_at: Instant,
    /// Since when the screen has rested after the user has broken off what the agent did. Before
    /// [`WAITS_AFTER`] is over, each output moves it.
    broken_off_at: Option<Instant>,
}

impl Session {
    /// For an agent that starts at `now`. `has_work` is whether it has a prompt.
    pub(crate) fn new(now: SystemTime, has_work: bool) -> Self {
        Self {
            waiting: Waiting::new(now, has_work),
            last_output: None,
            typed: Typed::default(),
            asks: false,
            stirred_at: Instant::now(),
            broken_off_at: None,
        }
    }

    /// Takes in that the agent has said something, whatever it is. If that shows that it is
    /// `in_turn`, the user has not broken that turn off.
    pub(crate) fn heard(&mut self, in_turn: bool) {
        self.stirred_at = Instant::now();
        if in_turn {
            self.broken_off_at = None;
        }
    }

    /// For how long the agent has said and printed nothing, and no client has sent anything. The time
    /// in which the machine slept does not count.
    pub(crate) fn quiet(&self) -> Duration {
        self.stirred_at.elapsed()
    }

    /// Whether the user has broken off what the agent did: with a single Esc or ctrl+c, after which
    /// the screen rested for [`WAITS_AFTER`]. This does not find every way to do that.
    pub(crate) fn is_broken_off(&self) -> bool {
        let since = self.broken_off_at;
        since.is_some_and(|since| since.elapsed() >= WAITS_AFTER)
    }

    /// Takes in that the agent has said that it needs the answer to a question.
    pub(crate) fn asks(&mut self) {
        self.asks = true;
        // The question itself is drawn after that.
        self.waiting.moves_anew();
    }

    /// Whether the agent seems to need the answer to a question.
    pub(crate) fn seems_to_ask(&self) -> bool {
        self.asks
    }

    /// Takes in that the agent has said something else, so that it is past its question.
    pub(crate) fn goes_on(&mut self) {
        self.asks = false;
    }

    /// Takes in that the agent has said that it just got a message. Some terminals send Enter as
    /// something else, so this can be the first sign that it works. If the user has broken that off
    /// by now, it waits as soon as it is quiet.
    pub(crate) fn got_message(&mut self, now: SystemTime) {
        self.goes_on();
        self.waiting.told(now, false);
    }

    pub(crate) fn activity(&self, now: SystemTime) -> Activity {
        Activity {
            last_output: self.last_output,
            last_operation: None,
            waits_for_user: self.waiting.waits(now),
        }
    }

    /// Whether the user has sent the agent a message.
    pub(crate) fn was_told(&self) -> bool {
        self.typed.has_message
    }

    pub(crate) fn printed(&mut self, now: SystemTime) {
        self.last_output = Some(now);
        let works = self.waiting.printed(now);
        if works {
            self.asks = false;
        }
        self.stirred_at = Instant::now();
        if !self.is_broken_off() {
            // It has not rested for long enough yet.
            self.broken_off_at = self.broken_off_at.map(|_| self.stirred_at);
        } else if works {
            // The key has broken off something else, such as a dialog.
            self.broken_off_at = None;
        }
    }

    pub(crate) fn resized(&mut self, now: SystemTime) {
        self.waiting.stirred(now);
    }

    /// Takes in `bytes` that a client sent for the agent.
    pub(crate) fn typed(&mut self, bytes: &[u8], now: SystemTime) {
        let is_message = self.typed.take(bytes);
        let breaks_off = BREAKS.contains(&bytes);
        self.stirred_at = Instant::now();
        if breaks_off {
            self.broken_off_at = Some(self.stirred_at);
        } else if !self.is_broken_off() && !is_from_terminal(bytes) {
            // What looked like Esc can be the first byte of another key.
            self.broken_off_at = None;
        }
        // An escape sequence can have the byte of Enter in it, but does not send.
        if bytes.contains(&ENTER) && !bytes.starts_with(&[ESCAPE]) {
            self.waiting.told(now, is_message);
            // It answers a question too. An agent says nothing after a no.
            self.asks = false;
        } else if breaks_off {
            self.waiting.broken_off(now);
            self.asks = false;
        } else {
            self.waiting.stirred(now);
        }
    }

    /// Goes on as if nothing had happened for `time` until now, in which the machine was awake.
    #[cfg(test)]
    pub(crate) fn passes(&mut self, time: Duration) {
        self.stirred_at -= time;
        if let Some(at) = &mut self.broken_off_at {
            *at -= time;
        }
    }

    /// Goes on as if the agent had printed something last right before the machine slept for `time`
    /// until `now`.
    #[cfg(test)]
    pub(crate) fn sleeps_until(&mut self, now: SystemTime, time: Duration) {
        self.waiting = Waiting::new(now - time, false);
        self.last_output = Some(now - time);
    }
}

/// What the user typed, to tell a message from what only answers a dialog or leaves.
/// Whatever is not clear counts as a message.
#[derive(Debug, Default)]
struct Typed {
    /// What was typed since the last Enter.
    line: Vec<u8>,
    has_message: bool,
}

impl Typed {
    /// Takes in `bytes`, and returns whether they sent a message.
    fn take(&mut self, bytes: &[u8]) -> bool {
        let is_message = if is_from_terminal(bytes) {
            // Something typed may have come with it.
            bytes.contains(&ENTER)
        } else if bytes.starts_with(&[ESCAPE]) {
            self.line.extend_from_slice(bytes);
            false
        } else {
            let mut is_message = false;
            for &byte in bytes {
                is_message |= self.press(byte);
            }
            is_message
        };
        self.has_message |= is_message;
        is_message
    }

    /// Takes in one key, and returns whether it sent a message.
    fn press(&mut self, byte: u8) -> bool {
        const CTRL_C: u8 = 0x03;
        const CTRL_U: u8 = 0x15;
        const BACKSPACE: u8 = 0x7f;
        match byte {
            ENTER => {
                let line = std::mem::take(&mut self.line);
                let line = line.trim_ascii();
                return !line.is_empty() && !FAREWELLS.contains(&line);
            }
            CTRL_C | CTRL_U => self.line.clear(),
            BACKSPACE => drop(self.line.pop()),
            _ => self.line.push(byte),
        }
        false
    }
}

/// Whether a terminal sends `bytes` on its own: that it has the focus, what the mouse
/// does, and answers to questions of the agent.
fn is_from_terminal(bytes: &[u8]) -> bool {
    let known: [&[u8]; 7] = [
        b"\x1b[I", b"\x1b[O", b"\x1b[<", b"\x1b[?", b"\x1b[>", b"\x1b]", b"\x1bP",
    ];
    let is_answer = bytes.starts_with(b"\x1b[") && matches!(bytes.last(), Some(b'R' | b'n'));
    is_answer || known.iter().any(|start| bytes.starts_with(start))
}

#[cfg(test)]
mod tests;
