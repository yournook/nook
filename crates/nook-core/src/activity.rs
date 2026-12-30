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

use std::collections::BTreeSet;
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

/// How long after Enter the agent says at the latest that it got the line. One of which it says nothing
/// went somewhere else, such as into a menu.
const HEARD_WITHIN: Duration = Duration::from_secs(30);

const ENTER: u8 = b'\r';
const ESCAPE: u8 = 0x1b;

/// What Esc and ctrl+c send, each alone. In the second way, a terminal sends them that tells an agent
/// of every key. This is only for what a person sees: there are more ways, and with the keys of vim,
/// Esc breaks nothing off.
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
    /// The operations of the agent that have not ended, as it calls them. One without a name is
    /// there for good, because nobody can tell when it ends, and so is one that has left something
    /// running.
    under_way: BTreeSet<Option<String>>,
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

    /// Keeps that the operation `call` goes on from now on. What Nook refuses does not begin.
    pub(crate) fn begin_operation(&self, call: Option<String>) {
        self.watched().under_way.insert(call);
    }

    /// Keeps that the operation `call` has ended.
    pub(crate) fn end_operation(&self, call: String) {
        self.watched().under_way.remove(&Some(call));
    }

    /// Since when an agent that works on its own has done nothing, as far as it tells. `None` if it
    /// can do something now: if an operation goes on, or if it has told of none.
    pub(crate) fn rests_since(&self) -> Option<SystemTime> {
        let watched = self.watched();
        let is_known = watched.session.is_none() && watched.under_way.is_empty();
        watched.last_operation.filter(|_| is_known)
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
    /// When the agent last said something, its screen last showed that it works, or the user last
    /// pressed a key.
    ///
    /// The clock of an [`Instant`] stands still while the machine sleeps: it is `CLOCK_MONOTONIC` on
    /// Linux and `CLOCK_UPTIME_RAW` on macOS. A `SystemTime` goes on, so that everything would have
    /// rested for long right after the machine wakes.
    stirred_at: Instant,
    /// When the agent last said that somebody broke off what it did, its screen last showed that it
    /// works, or the user last did something, whose answers on the screen can hide that it works.
    rests_since: Instant,
    /// What the screen has done since the user last did something or the agent was last broken off.
    alone: Waiting,
    /// Whether the screen has moved [`alone`](Self::alone) since the agent was last broken off.
    works_again: bool,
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
            rests_since: Instant::now(),
            alone: Waiting::new(now, false),
            works_again: false,
        }
    }

    /// Takes in that the agent has said something, whatever it is.
    pub(crate) fn heard(&mut self) {
        self.stirred_at = Instant::now();
    }

    /// For how long the agent has said nothing, its screen has shown no work, and the user has pressed
    /// no key. A clock on the screen that moves once in a while is no work. The time in which the
    /// machine slept does not count.
    pub(crate) fn quiet(&self) -> Duration {
        self.stirred_at.elapsed()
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

    /// Takes in that what the agent did was broken off. It waits as soon as it is quiet.
    fn broken_off(&mut self, now: SystemTime) {
        self.goes_on();
        self.waiting.broken_off(now);
    }

    /// The same, as the agent itself says it. It can go on at once with a message that was waiting.
    pub(crate) fn interrupted(&mut self, now: SystemTime) {
        self.broken_off(now);
        self.stirred(now);
        self.works_again = false;
    }

    fn stirred(&mut self, now: SystemTime) {
        self.rests_since = Instant::now();
        self.alone = Waiting::new(now, false);
    }

    /// Whether the user has done nothing and the screen has shown no work for [`WAITS_AFTER`], also
    /// since the agent was last [`interrupted`](Self::interrupted). The time in which the machine slept does not count.
    pub(crate) fn has_rested(&self) -> bool {
        self.rests_since.elapsed() >= WAITS_AFTER
    }

    /// Whether the agent has gone on since it was last [`interrupted`](Self::interrupted), as far as
    /// its screen shows.
    pub(crate) fn works_again(&self) -> bool {
        self.works_again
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

    /// The last line that the user typed and sent, once. There is none if it answered a question of the
    /// agent, if they sent nothing since the last time, or if that was too long ago for a message that
    /// the agent just got.
    pub(crate) fn take_line(&mut self) -> Option<Line> {
        let line = self.typed.sent.take();
        line.filter(|line| line.at.elapsed() < HEARD_WITHIN)
    }

    /// A turn is over, or the agent has started. So what was typed before can be about something else
    /// than what the user sees now, and a key can have answered a question.
    pub(crate) fn doubts_line(&mut self) {
        let typed = &mut self.typed;
        typed.is_doubtful |= !typed.line.is_empty();
        if let Some(sent) = &mut typed.sent {
            sent.is_sure = false;
        }
    }

    /// Whether the user has sent the agent a message.
    pub(crate) fn was_told(&self) -> bool {
        self.typed.has_message
    }

    pub(crate) fn printed(&mut self, now: SystemTime) {
        self.last_output = Some(now);
        if self.waiting.printed(now) {
            self.asks = false;
            self.stirred_at = Instant::now();
            self.rests_since = self.stirred_at;
        }
        self.works_again |= self.alone.printed(now);
    }

    pub(crate) fn resized(&mut self, now: SystemTime) {
        self.stirred(now);
        self.waiting.stirred(now);
    }

    /// Takes in `bytes` that a client sent for the agent.
    pub(crate) fn typed(&mut self, bytes: &[u8], now: SystemTime) {
        let is_message = self.typed.take(bytes);
        self.stirred(now);
        if !is_from_terminal(bytes) {
            self.stirred_at = Instant::now();
        }
        // An escape sequence can have the byte of Enter in it, but does not send.
        if bytes.contains(&ENTER) && !bytes.starts_with(&[ESCAPE]) {
            self.waiting.told(now, is_message);
            if self.asks {
                self.typed.sent = None;
            }
            // It answers a question too.
            self.asks = false;
        } else if BREAKS.contains(&bytes) {
            self.broken_off(now);
        } else {
            self.waiting.stirred(now);
        }
    }

    /// Goes on as if nothing had happened for `time` until now, in which the machine was awake.
    #[cfg(test)]
    pub(crate) fn passes(&mut self, time: Duration) {
        self.stirred_at -= time;
        self.rests_since -= time;
        if let Some(sent) = &mut self.typed.sent {
            sent.at -= time;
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
    /// Whether the next line may not be the whole message that the agent gets.
    is_doubtful: bool,
    /// The last line that was sent as a message, until somebody asks for it.
    sent: Option<Line>,
    has_message: bool,
}

/// A line that the user sent as a message.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Line {
    pub(crate) text: Vec<u8>,
    /// Whether it is all of a message that they wrote after the last turn, as far as the keys tell.
    pub(crate) is_sure: bool,
    /// When they pressed Enter.
    at: Instant,
}

#[cfg(test)]
impl Line {
    /// A line that was sent just now.
    pub(crate) fn new(text: Vec<u8>, is_sure: bool) -> Self {
        let at = Instant::now();
        Self { text, is_sure, at }
    }
}

impl Typed {
    /// Takes in `bytes`, and returns whether they sent a message.
    fn take(&mut self, bytes: &[u8]) -> bool {
        let is_message = if is_from_terminal(bytes) {
            // Something typed may have come with it.
            bytes.contains(&ENTER)
        } else if bytes.starts_with(&[ESCAPE]) {
            // The cursor can be anywhere now, and an earlier message can stand there.
            self.is_doubtful = true;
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
        const NEW_ROW: u8 = b'\n';
        match byte {
            ENTER => {
                let line = std::mem::take(&mut self.line);
                let line = line.trim_ascii();
                let is_message = !line.is_empty() && !FAREWELLS.contains(&line);
                // After a backslash, the message goes on in the next line. A command can open a list, in
                // which a key without Enter chooses.
                let goes_on = line.ends_with(b"\\") || line.starts_with(b"/");
                let is_sure = !std::mem::replace(&mut self.is_doubtful, goes_on);
                let text = line.to_vec();
                let at = Instant::now();
                self.sent = is_message.then_some(Line { text, is_sure, at });
                return is_message;
            }
            CTRL_C => self.line.clear(),
            // It erases only in the row of the cursor. The rows before that stay.
            CTRL_U => {
                let row = self.line.iter().rposition(|byte| *byte == NEW_ROW);
                self.line.truncate(row.map_or(0, |at| at + 1));
            }
            // A whole character, whose later bytes all begin with the bits 10.
            BACKSPACE => {
                let start = self.line.iter().rposition(|byte| byte & 0xc0 != 0x80);
                self.line.truncate(start.unwrap_or(0));
            }
            _ => {
                // Such as Ctrl+J for another row, or Ctrl+W and Ctrl+K, which erase a part. What is left
                // then depends on the editor of the agent, whatever is typed or erased later.
                self.is_doubtful |= byte.is_ascii_control();
                self.line.push(byte);
            }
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
