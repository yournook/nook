//! The dialog about an update, without its drawing: what it says, which buttons it has, and what
//! happens next. It does nothing by itself: a [`Worker`](super::Worker) does the [`Work`].

use std::borrow::Cow;

use nook_words::{said_by_daemon, say};

use super::{Line, Newer, News, Step, Version};

/// After how many looks the new program is asked again whether it can work with the daemon, if
/// nothing says that the daemon has changed.
const ASKS_AGAIN_AFTER: u8 = 15;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Stage {
    /// Asks GitHub, or reads the last answer.
    Looking,
    Offer(Newer),
    /// Nothing is newer than this version.
    Newest,
    Updating(Part),
    /// Asks the new program whether it can work with the daemon that runs.
    Opening(Version),
    /// It can, and the screen starts again once the person would lose nothing.
    Ready(Version),
    /// The screen is still the version before.
    Installed(Version),
    /// The new program cannot work with the daemon yet, for this reason.
    Waiting(Version, String),
    CouldNotLook(String),
    CouldNotUpdate(String),
}

/// The parts of an update, in their order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Part {
    Download,
    Check,
    Replace,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Progress {
    Done,
    Runs,
    Comes,
}

impl Part {
    pub const ALL: [Self; 3] = [Self::Download, Self::Check, Self::Replace];

    #[must_use]
    pub fn text(self) -> &'static str {
        match self {
            Self::Download => say!("Download the new version"),
            Self::Check => say!("Check its checksum"),
            Self::Replace => say!("Replace the program"),
        }
    }

    /// While `now` runs.
    #[must_use]
    pub fn progress(self, now: Self) -> Progress {
        match self.cmp(&now) {
            std::cmp::Ordering::Less => Progress::Done,
            std::cmp::Ordering::Equal => Progress::Runs,
            std::cmp::Ordering::Greater => Progress::Comes,
        }
    }
}

/// What a person can press.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Choice {
    Update,
    Later,
    StartAgain,
    TryAgain,
    Close,
}

impl Choice {
    #[must_use]
    pub fn text(self) -> &'static str {
        match self {
            Self::Update => say!("Update"),
            Self::Later => say!("Later"),
            Self::StartAgain => say!("Start again"),
            Self::TryAgain => say!("Try again"),
            Self::Close => say!("Close"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Work {
    /// Reads the last answer: what is newer `than` this version.
    Read {
        than: Version,
    },
    /// Asks GitHub first.
    Ask {
        than: Version,
    },
    Hide(Version),
    Update,
    TryToOpen,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Told {
    Newer(Result<Option<Newer>, String>),
    /// How many tasks and leads are active, if that is known.
    Active(Option<u32>),
    Step(Step),
    CanOpen(Result<(), String>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Next {
    Work(Work),
    /// The screen ends, and the program in its place is started.
    StartAgain,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dialog {
    own: Version,
    news: News,
    stage: Stage,
    /// What runs goes on without it.
    is_open: bool,
    active: Option<u32>,
    /// The person has pressed a button that ends with the new version, so the screen starts again
    /// by itself once that is possible.
    starts: bool,
    /// For [`Stage::Waiting`], until the new program is asked again.
    looks_left: u8,
    /// What did not work after the program was replaced.
    problem: Option<String>,
    other_command: Option<&'static str>,
}

impl Dialog {
    /// For a screen of the version `own`. `other_command` is that of
    /// [`other_command`](super::other_command).
    #[must_use]
    pub fn new(own: Version, other_command: Option<&'static str>) -> Self {
        Self {
            own,
            news: News::default(),
            stage: Stage::Looking,
            is_open: false,
            active: None,
            starts: false,
            looks_left: 0,
            problem: None,
            other_command,
        }
    }

    #[must_use]
    pub fn is_open(&self) -> bool {
        self.is_open
    }

    #[must_use]
    pub fn stage(&self) -> &Stage {
        &self.stage
    }

    #[must_use]
    pub fn line(&self) -> Option<Line> {
        self.news.line()
    }

    /// For each [look](super::Watch::look).
    pub fn looked(&mut self, news: News) {
        let has_changed = self.news.waits.is_some() && news.waits.is_none();
        self.looks_left = if has_changed {
            0
        } else {
            self.looks_left.saturating_sub(1)
        };
        self.news = news;
    }

    /// If nothing newer is known, it looks for one at once.
    pub fn open(&mut self) -> Option<Next> {
        self.is_open = true;
        match self.stage {
            Stage::Updating(_)
            | Stage::Opening(_)
            | Stage::Ready(_)
            | Stage::Installed(_)
            | Stage::Waiting(..)
            | Stage::CouldNotUpdate(_) => return None,
            Stage::Looking | Stage::Offer(_) | Stage::Newest | Stage::CouldNotLook(_) => {}
        }
        if let Some(installed) = self.news.installed {
            self.stage = Stage::Installed(installed);
            return None;
        }
        self.stage = Stage::Looking;
        let than = self.own;
        Some(Next::Work(if self.news.newer.is_some() {
            Work::Read { than }
        } else {
            Work::Ask { than }
        }))
    }

    #[must_use]
    pub fn choices(&self) -> Vec<Choice> {
        use Choice::{Close, Later, StartAgain, TryAgain, Update};
        match &self.stage {
            Stage::Offer(_) if self.other_command.is_some() => vec![Later, Close],
            Stage::Offer(_) => vec![Update, Later, Close],
            Stage::Installed(_) => vec![StartAgain, Close],
            Stage::CouldNotLook(_) | Stage::CouldNotUpdate(_) => vec![TryAgain, Close],
            Stage::Looking
            | Stage::Newest
            | Stage::Updating(_)
            | Stage::Opening(_)
            | Stage::Ready(_)
            | Stage::Waiting(..) => vec![Close],
        }
    }

    /// Does nothing if the dialog does not have the button now.
    pub fn choose(&mut self, choice: Choice) -> Option<Next> {
        if !self.is_open || !self.choices().contains(&choice) {
            return None;
        }
        let work = match (choice, &self.stage) {
            (Choice::Later, Stage::Offer(newer)) => {
                self.is_open = false;
                Work::Hide(newer.version)
            }
            (Choice::TryAgain, Stage::CouldNotLook(_)) => {
                self.stage = Stage::Looking;
                Work::Ask { than: self.own }
            }
            (Choice::Update | Choice::TryAgain, _) => {
                self.stage = Stage::Updating(Part::Download);
                self.starts = true;
                self.problem = None;
                Work::Update
            }
            (Choice::StartAgain, &Stage::Installed(version)) => {
                self.stage = Stage::Opening(version);
                self.starts = true;
                Work::TryToOpen
            }
            (Choice::Later | Choice::StartAgain | Choice::Close, _) => {
                self.close();
                return None;
            }
        };
        Some(Next::Work(work))
    }

    /// The person is done with the dialog. What runs goes on.
    pub fn close(&mut self) {
        self.is_open = false;
        if matches!(self.stage, Stage::CouldNotUpdate(_)) {
            // They have read it, so the next time it offers the new version again.
            self.stage = Stage::Looking;
        }
    }

    pub fn told(&mut self, told: Told) {
        match told {
            Told::Active(active) => self.active = active,
            Told::Newer(newer) if self.stage == Stage::Looking => {
                self.stage = match newer {
                    Ok(Some(newer)) => Stage::Offer(newer),
                    Ok(None) => Stage::Newest,
                    Err(why) => Stage::CouldNotLook(why),
                };
            }
            Told::Newer(_) => {}
            Told::Step(step) => self.step(step),
            Told::CanOpen(can_open) => {
                let Stage::Opening(version) = self.stage else {
                    return;
                };
                self.looks_left = ASKS_AGAIN_AFTER;
                self.stage = match can_open {
                    Ok(()) => Stage::Ready(version),
                    Err(why) => Stage::Waiting(version, why),
                };
            }
        }
    }

    fn step(&mut self, step: Step) {
        self.stage = match step {
            Step::Downloading { .. } => Stage::Updating(Part::Download),
            Step::Checking => Stage::Updating(Part::Check),
            Step::Replacing => Stage::Updating(Part::Replace),
            Step::Updated {
                version,
                active_tasks,
                problem,
            } => {
                self.active = Some(active_tasks);
                // The person has to read it first.
                self.starts &= problem.is_none();
                self.problem = problem;
                Stage::Installed(version)
            }
            // Another screen was faster.
            Step::UpToDate { version, .. } if version > self.own => Stage::Installed(version),
            Step::UpToDate { .. } => Stage::Newest,
            Step::Failed { why } => Stage::CouldNotUpdate(why),
        };
    }

    /// A screen calls this again and again. `is_at_rest` says that nothing that the person has typed
    /// would be lost if the screen ended now.
    pub fn go_on(&mut self, is_at_rest: bool) -> Option<Next> {
        // Nothing can be typed while the dialog is open.
        if !self.starts || !(self.is_open || is_at_rest) {
            return None;
        }
        let version = match self.stage {
            Stage::Ready(_) => return Some(Next::StartAgain),
            Stage::Installed(version) => version,
            Stage::Waiting(version, _) if self.looks_left == 0 => version,
            _ => return None,
        };
        self.stage = Stage::Opening(version);
        Some(Next::Work(Work::TryToOpen))
    }

    /// What it says above the notes, each as a paragraph.
    #[must_use]
    pub fn sentences(&self) -> Vec<String> {
        let own = self.own;
        let mut all = vec![match &self.stage {
            Stage::Looking => say!("Looking for a new version…").to_owned(),
            Stage::Offer(Newer { version, .. }) => {
                say!("nook {version} is there. This is nook {own}.", version, own)
            }
            Stage::Newest => say!("nook {own} is the newest version.", own),
            Stage::Updating(_) => say!("If you close this, the update goes on.").to_owned(),
            Stage::Opening(version) | Stage::Ready(version) => {
                say!("nook {version} is installed and starts now.", version)
            }
            Stage::Installed(version) => say!(
                "nook {version} is installed, and this screen is still nook {own}. If you start it again, it opens in the new version, at the same project and the same task.",
                version,
                own
            ),
            Stage::Waiting(version, _) => say!(
                "nook {version} is installed, but it cannot work with the daemon that runs now. This screen stays nook {own}, and starts again in the new version by itself as soon as that is possible.",
                version,
                own
            ),
            Stage::CouldNotLook(why) => say!(
                "nook could not look for a new version: {why}",
                why = said_by_daemon(why)
            ),
            Stage::CouldNotUpdate(why) => say!(
                "The update did not work, and nook {own} stays: {why}",
                own,
                why = said_by_daemon(why)
            ),
        }];
        match &self.stage {
            Stage::Offer(newer) => all.push(self.before_the_press(newer.version)),
            Stage::Installed(_) => {
                let problem = self.problem.as_deref().map(said_by_daemon);
                all.extend(problem.map(Cow::into_owned));
            }
            Stage::Waiting(_, why) => {
                let why = said_by_daemon(why);
                all.push(say!("The new version says: {why}", why));
            }
            Stage::Newest => all.extend(self.news.waits.map(|version| {
                say!(
                    "The daemon is still the version before, because a task or a lead is active. It changes to nook {version} when nothing is active anymore.",
                    version
                )
            })),
            _ => {}
        }
        all
    }

    fn before_the_press(&self, version: Version) -> String {
        let own = self.own;
        match (self.other_command, self.active) {
            (Some(command), _) => say!(
                "Another program has installed this nook. Run `{command}` in a shell to update it.",
                command
            ),
            (None, None) => say!(
                "Tasks and leads that are active go on with nook {own}, and the daemon changes to nook {version} when nothing is active anymore.",
                own,
                version
            ),
            (None, Some(0)) => {
                say!("Nothing is active, so everything runs with the new version at once.")
                    .to_owned()
            }
            (None, Some(active)) => say!(
                one "{count} task or lead is active on this computer. It goes on with nook {own}, and the daemon changes to nook {version} when nothing is active anymore.",
                many "{count} tasks or leads are active on this computer. They go on with nook {own}, and the daemon changes to nook {version} when nothing is active anymore.",
                count = active,
                own,
                version
            ),
        }
    }
}

#[cfg(test)]
mod tests;
