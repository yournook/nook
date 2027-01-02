//! The dialog about an update, without its drawing: what it says, which buttons it has, and what
//! happens next. It does nothing by itself: a [`Worker`](super::Worker) does the [`Work`].

use nook_protocol::open_terminal::BusyTerminal;
use nook_words::{said_by_daemon, say};

use super::{Line, Newer, News, Step, Version};

/// After how many looks the new program is asked again whether it can work with the daemon, if
/// nothing says that the daemon has changed.
const ASKS_AGAIN_AFTER: u8 = 15;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Stage {
    /// Asks GitHub.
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
    /// This one is in the place of the program of this screen, and cannot do what it asks for.
    Older(Version),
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
    /// Asks GitHub what is newer. Without an answer, the last one counts.
    Ask,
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
    /// The version that can work with the daemon, or why none can.
    CanOpen(Result<Version, String>),
    /// The program in its place is this version, which is older than the screen. Nothing was done.
    Older(Version),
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
    /// What the daemon waits for after the update.
    terminals: Vec<BusyTerminal>,
    /// The person has pressed a button that ends with the new version, so the screen starts again
    /// by itself once that is possible.
    starts: bool,
    /// For [`Stage::Waiting`], until the new program is asked again.
    looks_left: u8,
    /// What did not work after the program was replaced.
    problem: Option<String>,
    /// What the person has read before they pressed.
    offered: Option<Version>,
    downloads: Option<Version>,
    can_be_replaced: bool,
}

impl Dialog {
    /// For a screen of the version `own`. `can_be_replaced` is that of its
    /// [`Program`](super::Program).
    #[must_use]
    pub fn new(own: Version, can_be_replaced: bool) -> Self {
        Self {
            own,
            news: News::default(),
            stage: Stage::Looking,
            is_open: false,
            active: None,
            terminals: Vec::new(),
            starts: false,
            looks_left: 0,
            problem: None,
            offered: None,
            downloads: None,
            can_be_replaced,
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
        self.stage = match (&self.stage, news.installed) {
            // What the new program has said is as old as a look, and the daemon can be another one.
            (&Stage::Ready(version), installed) => Stage::Installed(installed.unwrap_or(version)),
            (Stage::Installed(version) | Stage::Waiting(version, _), Some(installed))
                if installed != *version =>
            {
                Stage::Installed(installed)
            }
            _ => return,
        };
    }

    /// It always asks for the newest version, because the one that is known can be withdrawn.
    pub fn open(&mut self) -> Option<Next> {
        self.is_open = true;
        if matches!(self.stage, Stage::CouldNotUpdate(_)) || self.has_an_update() {
            return None;
        }
        self.stage = Stage::Looking;
        self.problem = None;
        Some(Next::Work(Work::Ask))
    }

    /// For a button that says by itself that it updates, where nobody has to read of the new version
    /// first. It only shows an update that runs or has been done already.
    pub fn update(&mut self) -> Option<Next> {
        self.is_open = true;
        if self.has_an_update() {
            return None;
        }
        self.offered = None;
        Some(Next::Work(self.begin()))
    }

    /// Whether one runs, or a newer version is in place.
    fn has_an_update(&mut self) -> bool {
        match self.stage {
            Stage::Updating(_)
            | Stage::Opening(_)
            | Stage::Ready(_)
            | Stage::Installed(_)
            | Stage::Waiting(..) => return true,
            Stage::Looking
            | Stage::Offer(_)
            | Stage::Newest
            | Stage::Older(_)
            | Stage::CouldNotLook(_)
            | Stage::CouldNotUpdate(_) => {}
        }
        if let Some(installed) = self.news.installed {
            self.stage = Stage::Installed(installed);
        }
        self.news.installed.is_some()
    }

    fn begin(&mut self) -> Work {
        self.downloads = None;
        self.stage = Stage::Updating(Part::Download);
        self.starts = true;
        self.problem = None;
        Work::Update
    }

    #[must_use]
    pub fn choices(&self) -> Vec<Choice> {
        use Choice::{Close, Later, StartAgain, TryAgain, Update};
        match &self.stage {
            Stage::Offer(_) if self.can_be_replaced => vec![Update, Later, Close],
            Stage::Installed(_) => vec![StartAgain, Close],
            Stage::CouldNotLook(_) | Stage::CouldNotUpdate(_) => vec![TryAgain, Close],
            Stage::Looking
            | Stage::Offer(_)
            | Stage::Newest
            | Stage::Older(_)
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
                Work::Ask
            }
            (Choice::Update | Choice::TryAgain, stage) => {
                if let Stage::Offer(newer) = stage {
                    self.offered = Some(newer.version);
                }
                self.begin()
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
                    Ok(opens) => Stage::Ready(opens),
                    Err(why) => Stage::Waiting(version, why),
                };
            }
            Told::Older(version) => {
                self.starts = false;
                self.stage = Stage::Older(version);
            }
        }
    }

    fn step(&mut self, step: Step) {
        self.stage = match step {
            Step::Downloading { version, .. } => {
                self.downloads = Some(version);
                Stage::Updating(Part::Download)
            }
            Step::Checking => Stage::Updating(Part::Check),
            Step::Replacing { .. } => Stage::Updating(Part::Replace),
            Step::Updated {
                version,
                active_tasks,
                terminals,
                problem,
            } => {
                self.active = Some(active_tasks);
                self.terminals = terminals;
                // The person has to read it first.
                self.starts &= problem.is_none();
                self.problem = problem;
                if version > self.own {
                    Stage::Installed(version)
                } else {
                    // An app was this version before, and only the program was older.
                    Stage::Newest
                }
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
            Stage::Older(version) => say!(
                "The program in the place of this nook {own} is nook {version} now, which is older. Run `nook self update` in a shell to update it.",
                own,
                version
            ),
        }];
        match &self.stage {
            Stage::Offer(_) if !self.can_be_replaced => all.push(
                say!("This is a build for developers, which does not replace itself. Build it again from newer code, or install a release.")
                    .to_owned(),
            ),
            Stage::Offer(newer) => all.extend([
                self.before_the_press(newer.version),
                self.about_the_leads().to_owned(),
            ]),
            Stage::Updating(_) => all.extend(self.instead()),
            Stage::Installed(_) => {
                all.extend(self.terminals.iter().map(BusyTerminal::waits));
                all.extend(self.said_problem());
            }
            Stage::Waiting(_, why) => {
                let why = said_by_daemon(why);
                all.push(say!("The new version says: {why}", why));
            }
            Stage::Newest => {
                all.extend(self.said_problem());
                all.extend(self.news.waits.map(|version| {
                    say!(
                        "The daemon is still the version before, because a task, a lead, or a terminal is active. It changes to nook {version} when nothing is active anymore.",
                        version
                    )
                }));
                all.extend(self.terminals.iter().map(BusyTerminal::waits));
            }
            _ => {}
        }
        all
    }

    fn said_problem(&self) -> Option<String> {
        self.problem
            .as_deref()
            .map(|why| said_by_daemon(why).into_owned())
    }

    /// Those that do not work are not active, and end when the daemon starts again.
    fn about_the_leads(&self) -> &'static str {
        match self.active {
            Some(0) => say!(
                "A lead or a terminal that is open ends, with what is typed in it and not sent."
            ),
            _ => say!(
                "Each lead and each terminal that is open ends then, with what is typed in it and not sent."
            ),
        }
    }

    /// If the update installs another version than the person has read of.
    fn instead(&self) -> Option<String> {
        let (offered, downloads) = (self.offered?, self.downloads?);
        (offered != downloads).then(|| {
            say!(
                "The newest version is nook {downloads} now, so the update installs that, and not nook {offered}.",
                downloads,
                offered
            )
        })
    }

    fn before_the_press(&self, version: Version) -> String {
        let own = self.own;
        match self.active {
            None => say!(
                "Tasks, leads, and terminals that are active go on with nook {own}, and the daemon changes to nook {version} when nothing is active anymore.",
                own,
                version
            ),
            Some(0) => say!("Nothing is active, so everything runs with the new version at once.")
                .to_owned(),
            Some(active) => say!(
                one "{count} task, lead, or terminal is active on this computer. It goes on with nook {own}, and the daemon changes to nook {version} when nothing is active anymore.",
                many "{count} tasks, leads, or terminals are active on this computer. They go on with nook {own}, and the daemon changes to nook {version} when nothing is active anymore.",
                count = active,
                own,
                version
            ),
        }
    }
}

#[cfg(test)]
mod tests;
