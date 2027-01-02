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
use nook_protocol::terminal::is_farewell;

pub(crate) const INTERVAL: Duration = Duration::from_secs(1);

pub(crate) const ENTER: u8 = b'\r';
pub(crate) const ESCAPE: u8 = 0x1b;

/// What Esc and ctrl+c send, each alone, also from a terminal that tells an agent of every key.
/// This is only for what a person sees: there are more ways, and with the keys of vim, Esc breaks
/// nothing off.
pub(crate) const BREAKS: [&[u8]; 4] = [b"\x1b", b"\x03", b"\x1b[27u", b"\x1b[99;5u"];

/// Ctrl+c from a terminal that tells an agent of every key.
const CTRL_C: &[u8] = b"\x1b[99;5u";

/// Esc and shift+tab, which change nothing in a text that is not sent.
const NO_TEXT: [&[u8]; 3] = [b"\x1b", b"\x1b[27u", b"\x1b[Z"];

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

    /// What somebody typed for the agent and did not send.
    pub(crate) fn unsent_text(&self) -> Vec<u8> {
        let watched = self.watched();
        let session = watched.session.as_ref();
        session.map_or_else(Vec::new, |session| session.unsent().to_vec())
    }

    pub(crate) fn has_unsent_text(&self) -> bool {
        let watched = self.watched();
        { watched.session.as_ref() }.is_some_and(|session| !session.unsent().is_empty())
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

    /// `bytes` are [`keys_in`] what a client sent. Returns whether they sent a message.
    pub(crate) fn typed(&mut self, bytes: &[u8], now: SystemTime) -> bool {
        let is_message = self.typed.take(bytes);
        self.pressed(bytes, now, is_message);
        is_message
    }

    /// Like [`Session::typed`], while the agent shows a question and no field for a text.
    pub(crate) fn answered(&mut self, bytes: &[u8], now: SystemTime) {
        self.pressed(bytes, now, false);
    }

    pub(crate) fn unsent(&self) -> &[u8] {
        &self.typed.line
    }

    fn pressed(&mut self, bytes: &[u8], now: SystemTime, is_message: bool) {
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
        let is_message = if NO_TEXT.contains(&bytes) {
            false
        } else if bytes == CTRL_C {
            self.line.clear();
            false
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
                return !line.trim_ascii().is_empty() && !is_farewell(&line);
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

/// What is left without that which a terminal itself sends: the focus, the mouse, and answers to
/// questions of the agent. Both can come at once.
pub(crate) fn keys_in(bytes: &[u8]) -> Vec<u8> {
    let (mut keys, mut rest) = (Vec::new(), bytes);
    while let Some(&first) = rest.first() {
        if let Some(len) = by_terminal(rest) {
            rest = &rest[len..];
        } else {
            keys.push(first);
            rest = &rest[1..];
        }
    }
    keys
}

/// How long the sequence of the terminal is with which `bytes` begin. One that does not end is all
/// of them.
fn by_terminal(bytes: &[u8]) -> Option<usize> {
    let after = bytes.strip_prefix(&[ESCAPE])?;
    let (kind, parameters) = after.split_first()?;
    let len = match kind {
        b'[' => {
            let end = parameters.iter().position(|it| (b'@'..=b'~').contains(it));
            let is_told = match (parameters.first()?, end.map(|at| parameters[at])) {
                (b'<' | b'?' | b'>', _) => true,
                (_, last) => matches!(last, Some(b'I' | b'O' | b'R' | b'n')),
            };
            is_told.then_some(end.map(|at| at + 3))?
        }
        b']' | b'P' => {
            let ends = |at: &usize| match parameters[*at] {
                0x07 => true,
                b'\\' => *at > 0 && parameters[at - 1] == ESCAPE,
                _ => false,
            };
            (0..parameters.len()).find(ends).map(|at| at + 3)
        }
        _ => return None,
    };
    // The rest of it can come later.
    len.or_else(|| (!bytes.contains(&ENTER)).then_some(bytes.len()))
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
