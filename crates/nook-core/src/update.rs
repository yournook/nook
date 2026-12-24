//! Whether there is a newer version of nook, as far as was asked.
//!
//! A command [looks](look) into a file for the last answer, and never waits for a new one. If
//! the last question is a day old, the command lets another process ask, which
//! [keeps the answer](keep_answer) for a later command.

use std::fmt;
use std::fs::{File, TryLockError};
use std::io::{self, Read as _, Seek as _, Write as _};
use std::str::FromStr;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::Error;
use crate::paths::NookDir;
use crate::private;

/// How long an answer counts.
const ASK_EVERY: Duration = Duration::from_hours(24);

/// The version of a release: three numbers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Version([u64; 3]);

impl Version {
    /// The version of this nook.
    ///
    /// # Panics
    ///
    /// Never, because every test of an update reads [`VERSION`](crate::VERSION) with it.
    #[must_use]
    pub fn own() -> Self {
        crate::VERSION.parse().expect("it is three numbers")
    }
}

impl FromStr for Version {
    type Err = Error;

    fn from_str(text: &str) -> Result<Self, Error> {
        let parts: Result<Vec<u64>, _> = text.split('.').map(str::parse).collect();
        let parts = parts.ok().and_then(|parts| parts.try_into().ok());
        parts
            .map(Self)
            .ok_or_else(|| Error::other(format!("{text:?} is not a version, such as 0.1.0")))
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self([major, minor, patch]) = self;
        write!(f, "{major}.{minor}.{patch}")
    }
}

/// The `[update]` section, which only `~/.nook/nook.toml` can have.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Update {
    /// Whether nook asks once a day if there is a newer version.
    pub check: bool,
}

impl Default for Update {
    fn default() -> Self {
        Self { check: true }
    }
}

/// What the file has.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
struct State {
    /// When somebody asked last, in seconds since 1970.
    asked_at: Option<u64>,
    /// The newest version, as of the last answer.
    newest: Option<Version>,
    /// Whether the user has read of that answer.
    is_told: bool,
}

/// What a command has to do.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Found {
    /// A version that is newer than this one, which the user has not read of since the last
    /// answer.
    pub newer: Option<Version>,
    /// Whether to ask again. The question counts as asked.
    pub is_due: bool,
}

impl State {
    /// What a command of the version `own` has to do at `now`, and the state after it.
    fn look(mut self, own: Version, now: u64) -> (Found, Self) {
        let newer = self.newest.filter(|&newest| !self.is_told && newest > own);
        self.is_told |= newer.is_some();
        // A clock that was ahead must not put the next question off.
        let age = self.asked_at.and_then(|asked| now.checked_sub(asked));
        let is_due = age.is_none_or(|age| age >= ASK_EVERY.as_secs());
        if is_due {
            self.asked_at = Some(now);
        }
        (Found { newer, is_due }, self)
    }
}

/// Looks for the last answer, and records that the user reads of it and that somebody asks
/// again, if [`Found`] says so. Another command that looks at the same time finds nothing.
///
/// # Errors
///
/// Fails if the file cannot be read and written, such as without a data directory.
pub fn look(nook: &NookDir, now: SystemTime) -> io::Result<Found> {
    let mut file = open(nook)?;
    match file.try_lock() {
        Ok(()) => {}
        Err(TryLockError::WouldBlock) => return Ok(Found::default()),
        Err(TryLockError::Error(error)) => return Err(error),
    }
    let now = now.duration_since(UNIX_EPOCH).unwrap_or_default().as_secs();
    let (found, after) = read(&mut file)?.look(Version::own(), now);
    if found != Found::default() {
        write(&mut file, after)?;
    }
    // A child that another thread starts now would keep the lock for a moment.
    file.unlock()?;
    Ok(found)
}

/// Keeps `newest`, the answer to the last question.
///
/// # Errors
///
/// Fails if the file cannot be read and written.
pub fn keep_answer(nook: &NookDir, newest: Version) -> io::Result<()> {
    let mut file = open(nook)?;
    file.lock()?;
    let answered = State {
        newest: Some(newest),
        is_told: false,
        ..read(&mut file)?
    };
    write(&mut file, answered)?;
    file.unlock()
}

/// Opens the file, which is locked while it is used. Creates no directory.
fn open(nook: &NookDir) -> io::Result<File> {
    let mut options = private::file();
    options.read(true).write(true).truncate(false);
    options.open(nook.update_check())
}

/// What the file has, or nothing if it is new or damaged.
fn read(file: &mut File) -> io::Result<State> {
    let mut text = Vec::new();
    file.read_to_end(&mut text)?;
    Ok(serde_json::from_slice(&text).unwrap_or_default())
}

fn write(file: &mut File, state: State) -> io::Result<()> {
    file.set_len(0)?;
    file.rewind()?;
    file.write_all(&serde_json::to_vec(&state)?)
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::time::{Duration, UNIX_EPOCH};

    use nook_test_support::TempHome;

    use super::{Found, State, Version, keep_answer, look};
    use crate::paths::NookDir;

    const DAY: u64 = 24 * 60 * 60;

    fn version(text: &str) -> Version {
        text.parse().unwrap()
    }

    #[test]
    fn versions_are_compared_by_their_numbers() {
        let mut versions = ["0.10.0", "1.0.0", "0.9.1", "0.9.0"].map(version);
        versions.sort();
        let sorted = versions.map(|version| version.to_string());
        assert_eq!(sorted, ["0.9.0", "0.9.1", "0.10.0", "1.0.0"]);
        for wrong in ["", "1.2", "1.2.3.4", "v1.2.3", "1.2.3-rc.1"] {
            let error = wrong.parse::<Version>().unwrap_err().to_string();
            assert!(error.contains("is not a version"), "{error}");
        }
    }

    #[test]
    fn it_is_asked_again_after_a_day_or_if_the_clock_was_ahead() {
        let is_due = |asked_at, now| {
            let state = State {
                asked_at,
                ..State::default()
            };
            let (found, after) = state.look(version("0.1.0"), now);
            let asked = if found.is_due { Some(now) } else { asked_at };
            assert_eq!(after.asked_at, asked);
            found.is_due
        };
        assert!(is_due(None, 5));
        assert!(!is_due(Some(5), 5));
        assert!(!is_due(Some(5), 5 + DAY - 1));
        assert!(is_due(Some(5), 5 + DAY));
        assert!(is_due(Some(5), 4));
    }

    #[test]
    fn only_a_newer_version_is_told_and_once_for_each_answer() {
        let own = version("0.2.0");
        for (newest, is_newer) in [("0.1.9", false), ("0.2.0", false), ("0.2.1", true)] {
            let state = State {
                asked_at: Some(5),
                newest: Some(version(newest)),
                is_told: false,
            };
            let (found, after) = state.look(own, 5);
            assert_eq!(found.newer, is_newer.then(|| version(newest)));
            assert_eq!(after.look(own, 5).0.newer, None, "{newest} again");
        }
    }

    #[test]
    fn an_answer_is_kept_for_the_next_command_and_a_damaged_file_is_as_none() {
        let home = TempHome::new();
        let nook = NookDir::new(home.nook_dir());
        let now = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        look(&nook, now).unwrap_err();
        assert!(!home.nook_dir().exists(), "no directory was created");
        nook.create().unwrap();
        let found = |newer: Option<&str>, is_due| Found {
            newer: newer.map(version),
            is_due,
        };

        assert_eq!(look(&nook, now).unwrap(), found(None, true));
        assert_eq!(look(&nook, now).unwrap(), found(None, false));
        keep_answer(&nook, version("99.0.0")).unwrap();
        assert_eq!(look(&nook, now).unwrap(), found(Some("99.0.0"), false));
        assert_eq!(look(&nook, now).unwrap(), found(None, false));
        // The next answer is told again, also if it is shorter in the file.
        keep_answer(&nook, version("99.0.0")).unwrap();
        keep_answer(&nook, version("9.0.0")).unwrap();
        assert_eq!(look(&nook, now).unwrap(), found(Some("9.0.0"), false));

        fs::write(nook.update_check(), "{").unwrap();
        assert_eq!(look(&nook, now).unwrap(), found(None, true));
        assert_eq!(look(&nook, now).unwrap(), found(None, false));
    }

    #[test]
    fn a_command_does_not_wait_for_another_one_that_looks() {
        let home = TempHome::new();
        let nook = NookDir::new(home.nook_dir());
        nook.create().unwrap();
        let other = super::open(&nook).unwrap();
        other.lock().unwrap();

        assert_eq!(look(&nook, UNIX_EPOCH).unwrap(), Found::default());
    }
}
