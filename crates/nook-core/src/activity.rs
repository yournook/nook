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

use crate::event::unix_millis;
use crate::task_log::{self, LogFiles, Step};
use crate::turn::Waiting;

/// How often a subscription looks for what is new.
pub(crate) const INTERVAL: Duration = Duration::from_secs(1);

/// How long there is no sign before a task says so. A build or an answer often takes some
/// seconds without a line.
const QUIET_AFTER: Duration = Duration::from_mins(1);

/// What a user types to leave an agent, which is no message to it.
const FAREWELLS: [&[u8]; 4] = [b"/exit", b"/quit", b"exit", b"quit"];

const ENTER: u8 = b'\r';
const ESCAPE: u8 = 0x1b;

/// What ctrl+c sends.
const CTRL_C: u8 = 0x03;

/// How a pasted text begins and ends.
const PASTE: [&[u8]; 2] = [b"\x1b[200~", b"\x1b[201~"];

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
    /// Whether the agent waited when the user pressed Enter last, which wakes it, and sent a message
    /// with that.
    waited: bool,
    /// Since when the agent needs the answer to a question, if it has said so and nothing has shown
    /// since that this is over.
    asks_since: Option<SystemTime>,
}

impl Session {
    /// For an agent that starts at `now`. `has_work` is whether it has a prompt.
    pub(crate) fn new(now: SystemTime, has_work: bool) -> Self {
        Self {
            waiting: Waiting::new(now, has_work),
            last_output: None,
            typed: Typed::default(),
            waited: false,
            asks_since: None,
        }
    }

    /// Takes in that the agent has said that it needs the answer to a question.
    pub(crate) fn asks(&mut self, now: SystemTime) {
        self.asks_since = Some(now);
    }

    /// Takes in that the agent has said something else, so that it is past its question.
    pub(crate) fn goes_on(&mut self) {
        self.asks_since = None;
    }

    /// Takes in that the agent has said that it just got a message. Some terminals send Enter as
    /// something else, so this can be the first sign that it works. If the user has broken that off
    /// by now, it waits as soon as it is quiet.
    pub(crate) fn got_message(&mut self, now: SystemTime) {
        self.goes_on();
        self.waiting.told(now, false);
    }

    /// For how long the agent has needed the answer to a question, if it does.
    pub(crate) fn asks_for(&self, now: SystemTime) -> Option<Duration> {
        let since = self.asks_since?;
        // The clock can have been set back.
        Some(now.duration_since(since).unwrap_or_default())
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

    /// Whether the agent, which says that it just got a message, waited for that. True for no more
    /// than one message for each time that the user pressed Enter.
    pub(crate) fn take_waited(&mut self, now: SystemTime) -> bool {
        // Some terminals send Enter as something else, which does not wake it.
        std::mem::take(&mut self.waited) || self.waiting.waits(now)
    }

    pub(crate) fn printed(&mut self, now: SystemTime) {
        self.last_output = Some(now);
        if self.waiting.printed(now) {
            self.asks_since = None;
        }
    }

    pub(crate) fn resized(&mut self, now: SystemTime) {
        self.waiting.stirred(now);
    }

    /// Takes in `bytes` that a client sent for the agent.
    pub(crate) fn typed(&mut self, bytes: &[u8], now: SystemTime) {
        let is_message = self.typed.take(bytes);
        // An escape sequence can have the byte of Enter in it, but does not send.
        if bytes.contains(&ENTER) && !bytes.starts_with(&[ESCAPE]) {
            // The answer to a dialog wakes it too, but it goes on with the message before then.
            self.waited = is_message && self.waiting.waits(now);
            self.waiting.told(now, is_message);
            // It answers a question too. An agent says nothing after a no.
            self.asks_since = None;
        } else if breaks_off(bytes) {
            self.waiting.broken_off(now);
            self.asks_since = None;
        } else {
            self.waiting.stirred(now);
        }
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

/// Whether one of the keys in `bytes` breaks off what an agent does: Esc or ctrl+c, also as a terminal
/// sends them that tells an agent of every key.
fn breaks_off(mut bytes: &[u8]) -> bool {
    if is_from_terminal(bytes) {
        return false;
    }
    while let Some((&first, rest)) = bytes.split_first() {
        bytes = match (first, rest) {
            (CTRL_C, _) | (ESCAPE, [] | [ESCAPE]) => return true,
            _ if bytes.starts_with(PASTE[0]) => {
                let end = bytes.windows(PASTE[1].len()).position(|it| it == PASTE[1]);
                end.map_or(&[], |end| &bytes[end + PASTE[1].len()..])
            }
            (ESCAPE, [b'[', sequence @ ..]) => {
                let end = sequence
                    .iter()
                    .position(|byte| (0x40..=0x7e).contains(byte));
                let Some(end) = end else { return false };
                let parameters = &sequence[..end];
                let is_it = match sequence[end] {
                    b'u' => is_break(parameters),
                    // Of xterm: `CSI 27 ; <modifiers> ; <key> ~`.
                    b'~' => match *parameters.split(|&byte| byte == b';').collect::<Vec<_>>() {
                        [b"27", modifiers, key] => is_break(&[key, b";", modifiers].concat()),
                        _ => false,
                    },
                    _ => false,
                };
                if is_it {
                    return true;
                }
                &sequence[end + 1..]
            }
            // With alt, as the arrow in `ESC ESC [ A`.
            (ESCAPE, [ESCAPE, b'[' | b'O', ..]) => rest,
            (ESCAPE, [ESCAPE, ..]) => return true,
            (ESCAPE, [b'O', _, rest @ ..] | [_, rest @ ..]) => rest,
            _ => rest,
        };
    }
    false
}

/// Whether the key with these `parameters` in the kitty keyboard protocol is Esc or ctrl+c and is
/// pressed. They are `<key>:<others>;<modifiers>:<event>;<text>`.
fn is_break(parameters: &[u8]) -> bool {
    const CTRL: u32 = 4;
    /// Caps lock and num lock, which can be on with every key.
    const LOCKS: u32 = 64 | 128;
    const RELEASED: u32 = 3;
    let mut parts = parameters.split(|&byte| byte == b';').map(|part| {
        let numbers = part.split(|&byte| byte == b':');
        numbers.map(|it| str::from_utf8(it).ok()?.parse::<u32>().ok())
    });
    let key = parts.next().and_then(|mut part| part.next()).flatten();
    let (mut modifiers, mut event) = (None, None);
    if let Some(mut part) = parts.next() {
        modifiers = part.next().flatten();
        event = part.next().flatten();
    }
    let held = modifiers.unwrap_or(1).saturating_sub(1) & !LOCKS;
    [(Some(27), 0), (Some(99), CTRL)].contains(&(key, held)) && event != Some(RELEASED)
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
