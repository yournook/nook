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
use crate::text::{everything, one_line};

pub use dialog::{Choice, Dialog, Next, Part, Progress, Stage, Told, Work};
pub use fits::ensure_fits;
pub use program::{Program, Step, Target, output_of, own_program, version_of};
pub use state::{Found, keep_answer, keep_failure, keep_newest, keep_waiting, look};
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

/// Whether the person wants to hear of a newer version by themselves. With a build for developers,
/// they make the next one.
#[must_use]
pub fn is_wanted(nook: &NookDir, program: &Program) -> bool {
    let is_off = env::var_os(NO_UPDATE_CHECK).is_some_and(|value| !value.is_empty());
    program.can_be_replaced && !is_off && !is_in_task() && is_checked(nook)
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

/// A line of [`Newer::notes`] without its marks. A link in it stays what somebody wrote.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NoteLine {
    Heading(String),
    Point(String),
    Plain(String),
}

/// For [`Newer::notes`].
#[must_use]
pub fn note_lines(notes: &str) -> Vec<NoteLine> {
    let line = |line: &str| {
        let text = line.trim();
        let after_marks = text.trim_start_matches('#');
        let marks = text.len() - after_marks.len();
        let point = text.strip_prefix("- ").or_else(|| text.strip_prefix("* "));
        if let Some(point) = point {
            NoteLine::Point(without_bold(point.trim_start()))
        } else if (1..=6).contains(&marks) && after_marks.starts_with(' ') {
            NoteLine::Heading(without_bold(after_marks.trim_start()))
        } else {
            NoteLine::Plain(without_bold(line))
        }
    };
    notes.lines().map(line).collect()
}

/// Leaves what is between two \` as it is: `**` can be a part of a path there.
fn without_bold(text: &str) -> String {
    let parts = text.split('`').enumerate();
    let parts = parts.map(|(at, part)| match at % 2 {
        0 => part.replace("**", ""),
        _ => part.to_owned(),
    });
    parts.collect::<Vec<_>>().join("`")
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
    program: Program,
    /// The file in the place of the program, and its version if that is a newer one.
    in_place: Option<(u64, u64)>,
    installed: Option<Version>,
    news: News,
}

impl Watch {
    /// `program` is that of the screen, or the nook that an app works with.
    #[must_use]
    pub fn new(nook: NookDir, program: Program) -> Self {
        Self {
            in_place: program::file_id(&program.path).ok(),
            nook,
            program,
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
        let known = self.installed.max(Some(self.program.version));
        let newer = state.newest.filter(|&newest| Some(newest) > known);
        let is_shown = |newest| !state.is_hidden(newest) && is_wanted(&self.nook, &self.program);
        let newer = newer.filter(|&newest| is_shown(newest));
        self.news = News {
            newer,
            installed: self.installed,
            waits: waits(&self.nook, &state),
        };
        self.news
    }

    fn look_at_the_program(&mut self) {
        // Nobody replaces it with nothing, so it is there again the next time.
        let Ok(id) = program::file_id(&self.program.path) else {
            return;
        };
        if self.in_place != Some(id) {
            self.in_place = Some(id);
            let version = version_of(&self.program.path).ok();
            self.installed = version.filter(|&version| version > self.program.version);
        }
    }

    /// Lets the program ask for the newest version if that is due and the person wants it. It takes
    /// as long as the answer.
    pub fn ask_if_due(&self) {
        // The question is that of all commands and screens, so nobody takes it who cannot ask.
        let is_due = program::file_id(&self.program.path).is_ok()
            && is_wanted(&self.nook, &self.program)
            && state::take_question(&self.nook, SystemTime::now()).unwrap_or(false);
        if is_due && program::ask(&self.program.path).is_err() {
            // The program can have failed before it could keep that.
            let _ = keep_failure(&self.nook, SystemTime::now());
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
    program: Program,
    host: Option<String>,
    /// The `nook.app` whose screen this is.
    app: Option<PathBuf>,
}

impl Worker {
    /// `host` is the machine of the daemon that the screen works with, if it is another one.
    #[must_use]
    pub fn new(nook: NookDir, program: Program, host: Option<String>) -> Self {
        Self {
            nook,
            program,
            host,
            app: None,
        }
    }

    /// For the screen of the `nook.app` at this path, which an update brings to the version of the
    /// program. The [`Program`] is the one that updates both, with the version of the app.
    #[must_use]
    pub fn with_app(self, app: PathBuf) -> Self {
        Self {
            app: Some(app),
            ..self
        }
    }

    /// Takes as long as the work does, and can tell several things.
    pub fn perform(&self, work: Work, mut tell: impl FnMut(Told)) {
        match work {
            Work::Ask => {
                let asked = program::ask(&self.program.path);
                // The count comes first, because it is part of what the person reads before they
                // press.
                tell(Told::Active(self.active()));
                tell(Told::Newer(
                    match (asked, newer_than(&self.nook, self.program.version)) {
                        (Err(why), None) => Err(why),
                        (_, newer) => Ok(newer),
                    },
                ));
            }
            // If that fails, the line is there again, which is all.
            Work::Hide(version) => drop(state::hide(&self.nook, version)),
            Work::Update => self.update(tell),
            Work::TryToOpen => tell(self.try_to_open()),
        }
    }

    fn update(&self, mut tell: impl FnMut(Told)) {
        match (&self.app, version_of(&self.program.path)) {
            // An app is no reason to stay with an older program.
            (Some(app), _) => {
                program::update_with_app(&self.program, app, |step| tell(Told::Step(step)));
            }
            (None, Ok(version)) if self.is_too_old(version) => tell(Told::Older(version)),
            (None, _) => program::update(&self.program, None, |step| tell(Told::Step(step))),
        }
    }

    /// An older program does not know what a screen asks of it, such as after
    /// `nook self rollback`.
    fn is_too_old(&self, version: Version) -> bool {
        version < self.program.version
    }

    fn try_to_open(&self) -> Told {
        let program = &self.program.path;
        Told::CanOpen(match version_of(program) {
            Ok(version) if self.is_too_old(version) => return Told::Older(version),
            Ok(version) => program::can_open(program, self.host.as_deref()).map(|()| version),
            Err(error) => Err(one_line(&format!("{error:#}"))),
        })
    }

    /// `None` if the daemon does not say it.
    fn active(&self) -> Option<u32> {
        let probed = crate::probe(&self.nook).ok()?;
        Some(probed.map_or(0, |daemon| daemon.active_tasks))
    }
}

#[cfg(test)]
mod tests;
