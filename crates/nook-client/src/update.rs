//! Whether there is a newer version of nook, and the update to it, for the commands and for every
//! screen.
//!
//! A screen [watches](Watch) what is known, has a [line](Line) about it, and lets a [`Dialog`] say
//! what comes next. A [`Worker`] does that. Only the program `nook` replaces itself, with
//! `nook self update`, so there is one way for the commands and the screens.
//!
//! All of this is about the nook of this computer, also if the daemon is on another one.

mod dialog;
mod fits;
mod program;
mod state;
mod version;

use std::env;
use std::fs;
use std::path::PathBuf;
use std::time::{Duration, SystemTime};

use nook_protocol::paths::NookDir;
use nook_words::say;
use toml::Table;

use crate::LockHolder;
use crate::text::everything;

pub use dialog::{Choice, Dialog, Next, Part, Progress, Stage, Told, Work};
pub use fits::ensure_fits;
pub use program::{Step, other_command, output_of, own_program, version_of};
pub use state::{Found, keep_answer, keep_waiting, look};
pub use version::Version;

/// Turns the question and the line off, if it is not empty.
const NO_UPDATE_CHECK: &str = "NOOK_NO_UPDATE_CHECK";

/// How long a screen waits before it looks again.
pub const LOOK_EVERY: Duration = Duration::from_secs(2);

/// Whether the environment is that of a task, whose variables can come from the project.
#[must_use]
pub fn is_in_task() -> bool {
    env::var_os("NOOK_TASK_ID").is_some()
}

/// Whether the person wants to hear of a newer version by themselves.
#[must_use]
pub fn is_wanted(nook: &NookDir) -> bool {
    let is_off = env::var_os(NO_UPDATE_CHECK).is_some_and(|value| !value.is_empty());
    !is_off && !is_in_task() && is_checked(nook)
}

/// What `[update]` in `~/.nook/nook.toml` says. The daemon and the commands say what is wrong in
/// that file. Until it is right, nobody asks, because that may be what the person has turned off.
fn is_checked(nook: &NookDir) -> bool {
    let path = nook.config_file();
    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) => return error.kind() == std::io::ErrorKind::NotFound && !path.is_symlink(),
    };
    let Ok(settings) = text.parse::<Table>() else {
        return false;
    };
    let check = { settings.get("update") }.map(|update| update.get("check"));
    match check {
        None | Some(None) => true,
        Some(Some(check)) => check.as_bool().unwrap_or(false),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Newer {
    pub version: Version,
    /// What the release says is new, safe to show as plain text with its line breaks. `None` if
    /// nobody could read it.
    pub notes: Option<String>,
}

/// What a screen shows at once.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Line {
    New(Version),
    /// It took the place of the program of this screen.
    Installed(Version),
    /// The daemon starts again with it once nothing is active.
    Waits(Version),
}

impl Line {
    #[must_use]
    pub fn text(self) -> String {
        match self {
            Self::New(version) => say!("nook {version} is there", version),
            Self::Installed(version) => say!("nook {version} is installed", version),
            Self::Waits(version) => say!("nook {version} waits for active tasks", version),
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct News {
    /// Unless the person does not want to hear of it.
    pub newer: Option<Version>,
    /// The program that took the place of the one that the screen runs, if it is newer.
    pub installed: Option<Version>,
    /// The daemon that runs was told to start again with this version once nothing is active.
    pub waits: Option<Version>,
}

impl News {
    /// What the person can do something about comes first.
    #[must_use]
    pub fn line(&self) -> Option<Line> {
        let installed = self.installed.map(Line::Installed);
        let newer = self.newer.map(Line::New);
        { installed.or(newer) }.or(self.waits.map(Line::Waits))
    }
}

/// Looks at files only, so a screen can do it again and again.
#[derive(Debug)]
pub struct Watch {
    nook: NookDir,
    program: PathBuf,
    own: Version,
    /// The file in the place of the program, and its version if that is not `own`.
    in_place: Option<(u64, u64)>,
    installed: Option<Version>,
    news: News,
}

impl Watch {
    /// `program` has the version `own` now, which is that of the screen, or of the nook that an app
    /// works with.
    #[must_use]
    pub fn new(nook: NookDir, program: PathBuf, own: Version) -> Self {
        Self {
            in_place: program::file_id(&program).ok(),
            nook,
            program,
            own,
            installed: None,
            news: News::default(),
        }
    }

    /// What was found last stays if the file cannot be read.
    pub fn look(&mut self) -> News {
        self.look_at_the_program();
        let Ok(state) = state::read(&self.nook) else {
            return self.news;
        };
        let known = self.installed.max(Some(self.own));
        let newer = state.newest.filter(|&newest| Some(newest) > known);
        let newer = newer.filter(|&newest| !state.is_hidden(newest) && is_wanted(&self.nook));
        self.news = News {
            newer,
            installed: self.installed,
            waits: waits(&self.nook, &state),
        };
        self.news
    }

    fn look_at_the_program(&mut self) {
        // Nobody replaces it with nothing, so it is there again the next time.
        let Ok(id) = program::file_id(&self.program) else {
            return;
        };
        if self.in_place != Some(id) {
            self.in_place = Some(id);
            let version = version_of(&self.program).ok();
            self.installed = version.filter(|&version| version > self.own);
        }
    }

    /// Lets the program ask for the newest version if that is due and the person wants it. It takes
    /// as long as the answer.
    pub fn ask_if_due(&self) {
        let is_due = is_wanted(&self.nook)
            && state::take_question(&self.nook, SystemTime::now()).unwrap_or(false);
        if is_due {
            // Without a network, somebody asks again tomorrow.
            let _ = program::ask(&self.program);
        }
    }
}

/// The daemon that was told has gone once another process has its lock, or none.
fn waits(nook: &NookDir, state: &state::State) -> Option<Version> {
    let waits = state.waits?;
    match LockHolder::find(nook) {
        Ok(LockHolder::Daemon(Some(pid))) if pid.as_raw_nonzero().get() == waits.daemon => {
            Some(waits.version)
        }
        _ => None,
    }
}

/// Also if the person did not want to hear of it, because now they ask.
fn newer_than(nook: &NookDir, version: Version) -> Option<Newer> {
    let state = state::read(nook).ok()?;
    let newest = state.newest.filter(|&newest| newest > version)?;
    Some(Newer {
        version: newest,
        notes: state.notes_of(newest).map(safe).filter(|it| !it.is_empty()),
    })
}

/// The text comes from GitHub, which ends each line with two characters.
fn safe(notes: &str) -> String {
    everything(notes.replace("\r\n", "\n").trim())
}

/// Does what a [`Dialog`] asks for.
#[derive(Debug, Clone)]
pub struct Worker {
    nook: NookDir,
    program: PathBuf,
    host: Option<String>,
}

impl Worker {
    /// `host` is the machine of the daemon that the screen works with, if it is another one.
    #[must_use]
    pub fn new(nook: NookDir, program: PathBuf, host: Option<String>) -> Self {
        Self {
            nook,
            program,
            host,
        }
    }

    /// Takes as long as the work does, and can tell several things.
    pub fn perform(&self, work: Work, mut tell: impl FnMut(Told)) {
        match work {
            // The count comes first, because it is part of what the person reads before they press.
            Work::Read { than } => {
                tell(Told::Active(self.active()));
                tell(Told::Newer(Ok(newer_than(&self.nook, than))));
            }
            Work::Ask { than } => {
                let asked = program::ask(&self.program);
                tell(Told::Active(self.active()));
                tell(Told::Newer(asked.map(|()| newer_than(&self.nook, than))));
            }
            // If that fails, the line is there again, which is all.
            Work::Hide(version) => drop(state::hide(&self.nook, version)),
            Work::Update => program::update(&self.program, |step| tell(Told::Step(step))),
            Work::TryToOpen => {
                let can_open = program::can_open(&self.program, self.host.as_deref());
                tell(Told::CanOpen(can_open));
            }
        }
    }

    /// `None` if the daemon does not say it.
    fn active(&self) -> Option<u32> {
        let probed = crate::probe(&self.nook).ok()?;
        Some(probed.map_or(0, |daemon| daemon.active_tasks))
    }
}

#[cfg(test)]
mod tests;
