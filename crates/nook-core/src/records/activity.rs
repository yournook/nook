//! What the agent or the gate of a task is doing now. This changes all the time, so it is no event,
//! and nothing of it is written to the event store.
//!
//! The output of an interactive agent goes through the daemon, see [`crate::run::terminal`]. For
//! everything else, the last change of a log file is when it last printed something. Some agents
//! print only at their end, so the time of the last operation is kept too, see
//! [`crate::run::operation`].

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime};

use crate::records::task_log::{self, LogFiles, Step};
use crate::records::turn::Waiting;

pub use nook_protocol::activity::*;

pub(crate) const INTERVAL: Duration = Duration::from_secs(1);

/// What a user types to leave an agent is no message to it.
const FAREWELLS: [&[u8]; 4] = [b"/exit", b"/quit", b"exit", b"quit"];

const ENTER: u8 = b'\r';
const ESCAPE: u8 = 0x1b;

/// What Esc and ctrl+c send, each alone, also from a terminal that tells an agent of every key.
/// This is only for what a person sees: there are more ways, and with the keys of vim, Esc breaks
/// nothing off.
const BREAKS: [&[u8]; 4] = [b"\x1b", b"\x03", b"\x1b[27u", b"\x1b[99;5u"];

/// Clones share what is in here: the run says what there is to look at, and the scheduler looks.
#[derive(Debug, Clone, Default)]
pub struct Watch(Arc<Mutex<Watched>>);

#[derive(Debug, Default)]
struct Watched {
    logs: Option<PathBuf>,
    session: Option<Session>,
    last_operation: Option<SystemTime>,
}

impl Watch {
    pub(crate) fn follow(&self, logs: PathBuf) {
        self.watched().logs = Some(logs);
    }

    /// `has_work` is whether the agent has a prompt.
    pub(crate) fn begin_session(&self, has_work: bool) {
        self.watched().session = Some(Session::new(SystemTime::now(), has_work));
    }

    /// Whether the user has sent the agent a message.
    pub(crate) fn end_session(&self) -> bool {
        let session = self.watched().session.take();
        session.is_some_and(|session| session.was_told())
    }

    pub(crate) fn in_session(&self, happened: impl FnOnce(&mut Session, SystemTime)) {
        if let Some(session) = &mut self.watched().session {
            happened(session, SystemTime::now());
        }
    }

    /// An operation that the agent told of later can come first, because Nook answers several at
    /// once.
    pub(crate) fn heard_operation(&self, at: SystemTime) {
        let mut watched = self.watched();
        watched.last_operation = watched.last_operation.max(Some(at));
    }

    /// `None` if none has started. Reads the logs.
    pub(crate) fn activity(&self) -> Option<Activity> {
        let (logs, last_operation) = {
            let watched = self.watched();
            if let Some(session) = &watched.session {
                return Some(session.activity(SystemTime::now()));
            }
            (watched.logs.clone(), watched.last_operation)
        };
        of_logs(&logs?, last_operation)
    }

    fn watched(&self) -> MutexGuard<'_, Watched> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[derive(Debug)]
pub(crate) struct Session {
    waiting: Waiting,
    last_output: Option<SystemTime>,
    typed: Typed,
}

impl Session {
    /// `has_work` is whether the agent has a prompt.
    pub(crate) fn new(now: SystemTime, has_work: bool) -> Self {
        Self {
            waiting: Waiting::new(now, has_work),
            last_output: None,
            typed: Typed::default(),
        }
    }

    pub(crate) fn activity(&self, now: SystemTime) -> Activity {
        Activity {
            last_output: self.last_output,
            last_operation: None,
            waits_for_user: self.waiting.waits(now),
        }
    }

    pub(crate) fn was_told(&self) -> bool {
        self.typed.has_message
    }

    pub(crate) fn printed(&mut self, now: SystemTime) {
        self.last_output = Some(now);
        self.waiting.printed(now);
    }

    pub(crate) fn resized(&mut self, now: SystemTime) {
        self.waiting.stirred(now);
    }

    /// `bytes` are what a client sent.
    pub(crate) fn typed(&mut self, bytes: &[u8], now: SystemTime) {
        let is_message = self.typed.take(bytes);
        // An escape sequence can have the byte of Enter in it, but does not send.
        if bytes.contains(&ENTER) && !bytes.starts_with(&[ESCAPE]) {
            self.waiting.told(now, is_message);
        } else if BREAKS.contains(&bytes) {
            self.waiting.broken_off(now);
        } else {
            self.waiting.stirred(now);
        }
    }
}

/// Tells a message from what only answers a dialog or leaves. What is not clear counts as a
/// message.
#[derive(Debug, Default)]
struct Typed {
    line: Vec<u8>,
    has_message: bool,
}

impl Typed {
    /// Returns whether `bytes` sent a message.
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

    fn press(&mut self, byte: u8) -> bool {
        const CTRL_C: u8 = 0x03;
        const CTRL_U: u8 = 0x15;
        const BACKSPACE: u8 = 0x7f;
        const NEW_ROW: u8 = b'\n';
        match byte {
            ENTER => {
                let line = std::mem::take(&mut self.line);
                let line = line.trim_ascii();
                return !line.is_empty() && !FAREWELLS.contains(&line);
            }
            CTRL_C => self.line.clear(),
            // Ctrl+u erases only in the row of the cursor.
            CTRL_U => {
                let row = self.line.iter().rposition(|byte| *byte == NEW_ROW);
                self.line.truncate(row.map_or(0, |at| at + 1));
            }
            // The later bytes of a character begin with the bits 10.
            BACKSPACE => {
                let start = self.line.iter().rposition(|byte| byte & 0xc0 != 0x80);
                self.line.truncate(start.unwrap_or(0));
            }
            _ => self.line.push(byte),
        }
        false
    }
}

/// A terminal itself sends the focus, the mouse, and answers to questions of the agent.
fn is_from_terminal(bytes: &[u8]) -> bool {
    let known: [&[u8]; 7] = [
        b"\x1b[I", b"\x1b[O", b"\x1b[<", b"\x1b[?", b"\x1b[>", b"\x1b]", b"\x1bP",
    ];
    let is_answer = bytes.starts_with(b"\x1b[") && matches!(bytes.last(), Some(b'R' | b'n'));
    is_answer || known.iter().any(|start| bytes.starts_with(start))
}

/// The step is the one that writes to the last log in `logs`, the directory of one run.
/// `last_operation` is that of the agent.
pub(crate) fn of_logs(logs: &Path, last_operation: Option<SystemTime>) -> Option<Activity> {
    let LogFiles {
        step,
        stdout,
        stderr,
    } = task_log::existing(logs).pop()?;
    let printed = |path: &Path| {
        let metadata = path.metadata().ok().filter(|file| file.len() > 0)?;
        metadata.modified().ok()
    };
    (!matches!(step, Step::Setup | Step::Teardown)).then(|| Activity {
        last_output: printed(&stdout).max(printed(&stderr)),
        last_operation: last_operation.filter(|_| step == Step::Agent),
        waits_for_user: false,
    })
}

#[cfg(test)]
mod tests;
