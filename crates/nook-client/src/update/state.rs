//! What is known of newer versions, in one file for all commands and screens of a person. Nobody
//! waits for an answer: if the last question is a day old, whoever finds that out lets another
//! process ask.

use std::fs::{File, OpenOptions, TryLockError};
use std::io::{self, Read as _, Seek as _, Write as _};
use std::os::unix::fs::OpenOptionsExt as _;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use nook_protocol::paths::NookDir;
use serde::{Deserialize, Serialize};

use super::Version;

const ASK_EVERY: Duration = Duration::from_hours(24);

/// After a question without an answer, such as without a network.
const ASK_AGAIN_AFTER: Duration = Duration::from_hours(1);

/// In characters. A dialog is no place for more, and its text has a link to the whole of it.
const MAX_NOTES: usize = 20_000;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct State {
    /// In seconds since 1970.
    asked_at: Option<u64>,
    pub(super) newest: Option<Version>,
    /// Whether a command has told of `newest`. A screen tells of it as long as it is there.
    is_told: bool,
    /// This one and older ones are not told of.
    later: Option<Version>,
    notes: Option<Notes>,
    pub(super) waits: Option<Waits>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Notes {
    version: Version,
    text: String,
}

/// The daemon with this process ID was told to start again with `version` after its tasks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Waits {
    pub(super) daemon: i32,
    pub(super) version: Version,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Found {
    /// `None` if the user has read of it since the last answer, or wants to hear of it later.
    pub newer: Option<Version>,
    pub is_due: bool,
}

impl State {
    fn look(mut self, own: Version, now: u64) -> (Found, Self) {
        let newer = self.newest.filter(|&newest| {
            let is_news = !self.is_told && !self.is_hidden(newest);
            is_news && newest > own
        });
        self.is_told |= newer.is_some();
        let is_due = self.take_question(now);
        (Found { newer, is_due }, self)
    }

    /// Whether whoever calls this has to ask now.
    fn take_question(&mut self, now: u64) -> bool {
        // A clock that was ahead must not put the next question off.
        let age = self.asked_at.and_then(|asked| now.checked_sub(asked));
        let is_due = age.is_none_or(|age| age >= ASK_EVERY.as_secs());
        if is_due {
            self.asked_at = Some(now);
        }
        is_due
    }

    pub(super) fn is_hidden(&self, version: Version) -> bool {
        self.later >= Some(version)
    }

    pub(super) fn notes_of(&self, version: Version) -> Option<&str> {
        let notes = self.notes.as_ref().filter(|it| it.version == version)?;
        Some(&notes.text)
    }
}

/// For a command. Records that the user reads of the answer and that somebody asks again, if
/// [`Found`] says so. Another command that looks at the same time finds nothing.
pub fn look(nook: &NookDir, now: SystemTime) -> io::Result<Found> {
    let found = change_if_free(nook, |state| {
        let (found, after) = std::mem::take(state).look(Version::own(), seconds(now));
        *state = after;
        found
    })?;
    Ok(found.unwrap_or_default())
}

/// For a screen, which tells of the answer without an end. Returns whether it has to ask now.
pub(super) fn take_question(nook: &NookDir, now: SystemTime) -> io::Result<bool> {
    let is_due = change_if_free(nook, |state| state.take_question(seconds(now)))?;
    Ok(is_due.unwrap_or_default())
}

/// `notes` is what the release says is new. Without them, those that are known already stay.
pub fn keep_answer(nook: &NookDir, newest: Version, notes: Option<&str>) -> io::Result<()> {
    let notes = notes.map(|text| Notes {
        version: newest,
        text: text.chars().take(MAX_NOTES).collect(),
    });
    change(nook, |state| {
        state.newest = Some(newest);
        state.is_told = false;
        if notes.is_some() {
            state.notes = notes;
        }
    })
}

/// What an update has found. A command tells of it only if that is news.
pub fn keep_newest(nook: &NookDir, newest: Version) -> io::Result<()> {
    change(nook, |state| {
        if state.newest != Some(newest) {
            state.newest = Some(newest);
            state.is_told = false;
        }
    })
}

/// Nobody has answered, so the next question is due sooner.
pub fn keep_failure(nook: &NookDir, now: SystemTime) -> io::Result<()> {
    // Older versions read it too, and know only when somebody asked.
    let as_if_asked = now - ASK_EVERY + ASK_AGAIN_AFTER;
    change(nook, |state| state.asked_at = Some(seconds(as_if_asked)))
}

pub(super) fn hide(nook: &NookDir, version: Version) -> io::Result<()> {
    change(nook, |state| state.later = Some(version))
}

/// The daemon with the process ID `daemon` starts again with `version` once nothing is active.
pub fn keep_waiting(nook: &NookDir, daemon: i32, version: Version) -> io::Result<()> {
    change(nook, |state| state.waits = Some(Waits { daemon, version }))
}

pub(super) fn read(nook: &NookDir) -> io::Result<State> {
    let mut file = match File::open(nook.update_check()) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(State::default()),
        Err(error) => return Err(error),
    };
    // Who writes it is done in a moment.
    file.lock_shared()?;
    let state = state_in(&mut file)?;
    // A child that another thread starts now would keep the lock for a moment.
    file.unlock()?;
    Ok(state)
}

fn seconds(time: SystemTime) -> u64 {
    time.duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn change(nook: &NookDir, change: impl FnOnce(&mut State)) -> io::Result<()> {
    let mut file = open(nook)?;
    file.lock()?;
    write_changed(&mut file, change)
}

/// `None` if another process has the file now.
fn change_if_free<T>(
    nook: &NookDir,
    change: impl FnOnce(&mut State) -> T,
) -> io::Result<Option<T>> {
    let mut file = open(nook)?;
    match file.try_lock() {
        Ok(()) => write_changed(&mut file, change).map(Some),
        Err(TryLockError::WouldBlock) => Ok(None),
        Err(TryLockError::Error(error)) => Err(error),
    }
}

fn write_changed<T>(file: &mut File, change: impl FnOnce(&mut State) -> T) -> io::Result<T> {
    let before = state_in(file)?;
    let mut state = before.clone();
    let result = change(&mut state);
    if state != before {
        file.set_len(0)?;
        file.rewind()?;
        file.write_all(&serde_json::to_vec(&state)?)?;
    }
    // A child that another thread starts now would keep the lock for a moment.
    file.unlock()?;
    Ok(result)
}

pub(super) fn open(nook: &NookDir) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    options.mode(0o600).open(nook.update_check())
}

/// Nothing is known if the file is new or damaged.
fn state_in(file: &mut File) -> io::Result<State> {
    let mut text = Vec::new();
    file.read_to_end(&mut text)?;
    Ok(serde_json::from_slice(&text).unwrap_or_default())
}

#[cfg(test)]
mod tests;
