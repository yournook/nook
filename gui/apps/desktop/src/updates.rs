//! Newer versions of nook, which this app is a part of: what is known of them, and the update. What
//! the steps are and what the dialog says is in [`nook_client::update`], for every screen of nook.

use std::io;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::Duration;

use async_channel::Sender;
use gpui::{App, AppContext as _, Context, Entity, Global, Task};
use nook_app_model::LocalDaemon;
use nook_app_model::nook_client::update::{
    Choice, Dialog, LOOK_EVERY, Line, News, Next, Program, Stage, Told, Version, Watch, Work,
    Worker,
};
use nook_app_model::nook_protocol::paths::NookDir;
use nook_words::say;

use crate::nook::Nook;
use crate::open_at::{self, OpenAt};
use crate::screens::quit::end;
use crate::shell::Shell;
use crate::told::Told as ToldOf;
use hold::Hold;

mod hold;

const LOOKS_EVERY: Duration = if cfg!(test) {
    Duration::from_millis(5)
} else {
    LOOK_EVERY
};

/// Opens the app once this one has ended.
pub type Opens = Box<dyn Fn(&OpenAt) -> io::Result<()>>;

/// The nook that a person has installed, with this app.
pub struct Installed {
    pub nook: NookDir,
    /// The program `nook`, which updates both.
    pub program: PathBuf,
    /// The directory `nook.app`.
    pub app: PathBuf,
    /// The program in it, which is the one that runs.
    pub own: Program,
    pub opens: Opens,
}

impl Installed {
    /// `None` in a build for developers.
    fn own(home: &Path) -> Option<Self> {
        let own = { Program::own().ok() }.filter(|own| own.can_be_replaced)?;
        let app = open_at::bundle_of(&own.path)?.to_owned();
        let bundle = app.clone();
        let daemon = LocalDaemon::new(home);
        Some(Self {
            nook: daemon.nook().clone(),
            // Where it is installed, if it is not there.
            program: { daemon.program() }
                .map_or_else(|| home.join(".local/bin/nook"), Path::to_owned),
            app,
            own,
            opens: Box::new(move |at| at.open_later(&bundle)),
        })
    }
}

enum Heard {
    News(News),
    Told(Told),
}

/// What only the installed app has.
struct Ways {
    to_worker: Sender<Work>,
    opens: Opens,
    _follows: Task<()>,
}

pub struct Updates {
    dialog: Dialog,
    ways: Option<Ways>,
    /// The new version has said that it can open.
    is_ready: bool,
    has_ended: bool,
    waits: Option<Version>,
    shown: Shown,
}

/// What the screens say of it.
type Shown = (Option<Line>, Stage, Vec<String>);

struct TheUpdates(Entity<Updates>);

impl Global for TheUpdates {}

/// Looks for newer versions as long as the app runs, if a person has installed it.
pub fn start(home: &Path, cx: &mut App) {
    start_with(Installed::own(home), cx);
}

pub fn start_with(installed: Option<Installed>, cx: &mut App) {
    let updates = cx.new(|cx| {
        let can_be_replaced = { installed.as_ref() }.is_some_and(|it| it.own.can_be_replaced);
        let dialog = Dialog::new(Version::own(), can_be_replaced);
        let shown = (None, dialog.stage().clone(), Vec::new());
        Updates {
            dialog,
            ways: installed.map(|installed| Ways::new(installed, cx)),
            is_ready: false,
            has_ended: false,
            waits: None,
            shown,
        }
    });
    cx.set_global(TheUpdates(updates));
}

impl Ways {
    fn new(installed: Installed, cx: &Context<Updates>) -> Self {
        let Installed {
            nook,
            program,
            app,
            own,
            opens,
        } = installed;
        let (tell, heard) = async_channel::unbounded();
        let (to_worker, work) = async_channel::unbounded();
        let program = Program {
            path: program,
            ..own.clone()
        };
        // The screen is the app, and only `nook` can ask.
        let of_app = Watch::new(nook.clone(), own);
        let asks = Watch::new(nook.clone(), program.clone());
        let worker = Worker::new(nook, program, None).with_app(app);
        let tells = tell.clone();
        thread::spawn(move || watch(of_app, &asks, &tells));
        thread::spawn(move || {
            while let Ok(work) = work.recv_blocking() {
                worker.perform(work, |told| {
                    // The app can be closing, and an update goes on.
                    let _ = tell.send_blocking(Heard::Told(told));
                });
            }
        });
        let follows = cx.spawn(async move |updates, cx| {
            while let Ok(heard) = heard.recv().await {
                if { updates.update(cx, |it: &mut Updates, cx| it.hear(heard, cx)) }.is_err() {
                    return;
                }
            }
        });
        Self {
            to_worker,
            opens,
            _follows: follows,
        }
    }
}

fn watch(mut of_app: Watch, asks: &Watch, tell: &Sender<Heard>) {
    while tell.send_blocking(Heard::News(of_app.look())).is_ok() {
        asks.ask_if_due();
        thread::sleep(LOOKS_EVERY);
    }
}

impl Updates {
    #[must_use]
    pub fn of(cx: &App) -> Entity<Self> {
        cx.global::<TheUpdates>().0.clone()
    }

    /// For the sidebar.
    #[must_use]
    pub fn line(&self) -> Option<Line> {
        self.dialog.line()
    }

    /// Not so in a build for developers, which a release would take the place of.
    #[must_use]
    pub fn can_update(&self) -> bool {
        self.ways.is_some()
    }

    /// The daemon goes on with the version before until nothing is active.
    #[must_use]
    pub fn waits(&self) -> Option<Version> {
        self.waits
    }

    #[must_use]
    pub fn stage(&self) -> &Stage {
        self.dialog.stage()
    }

    #[must_use]
    pub fn sentences(&self, cx: &App) -> Vec<String> {
        if !self.can_update() {
            return vec![
                say!(
                    "This is a build for developers, which does not replace itself. Build it again from newer code, or install a release."
                )
                .to_owned(),
            ];
        }
        match self.held(cx) {
            Some((version, hold)) => {
                vec![say!("nook {version} is installed.", version), hold.says(cx)]
            }
            None => self.dialog.sentences(),
        }
    }

    #[must_use]
    pub fn choices(&self, cx: &App) -> Vec<Choice> {
        if self.can_update() && self.held(cx).is_none() {
            self.dialog.choices()
        } else {
            vec![Choice::Close]
        }
    }

    /// The version that would start now, and what comes first.
    fn held(&self, cx: &App) -> Option<(Version, Hold)> {
        let (&Stage::Installed(version) | &Stage::Opening(version) | &Stage::Ready(version)) =
            self.stage()
        else {
            return None;
        };
        let hold = self.is_ready.then(|| Hold::now(cx)).flatten();
        hold.map(|hold| (version, hold))
    }

    pub fn open(&mut self, cx: &mut Context<Self>) {
        let next = self.dialog.open();
        self.follow(next, cx);
    }

    /// As [`Self::open`], and begins the update at once, unless one runs or is done already.
    pub fn update(&mut self, cx: &mut Context<Self>) {
        let next = self.dialog.update();
        self.follow(next, cx);
    }

    pub fn choose(&mut self, choice: Choice, cx: &mut Context<Self>) {
        let next = self.dialog.choose(choice);
        self.follow(next, cx);
    }

    pub fn close(&mut self, cx: &mut Context<Self>) {
        self.dialog.close();
        cx.notify();
    }

    #[must_use]
    pub fn is_open(&self) -> bool {
        self.dialog.is_open()
    }

    fn hear(&mut self, heard: Heard, cx: &mut Context<Self>) {
        let was_updating = matches!(self.stage(), Stage::Updating(_));
        match heard {
            Heard::News(news) => {
                self.waits = news.waits;
                self.dialog.looked(news);
            }
            Heard::Told(told) => self.dialog.told(told),
        }
        self.is_ready = match self.stage() {
            Stage::Ready(_) => true,
            Stage::Installed(_) | Stage::Opening(_) => self.is_ready,
            _ => false,
        };
        let is_over = was_updating && !matches!(self.stage(), Stage::Updating(_));
        let nook = Nook::read(cx);
        if is_over && !nook.snapshot().link.is_online() {
            // The daemon can be the new one now, and the next try is some seconds away.
            nook.machine().connect_again();
        }
        self.go_on(cx);
        let shown = (self.line(), self.stage().clone(), self.sentences(cx));
        if self.shown != shown {
            self.shown = shown;
            cx.notify();
        }
    }

    /// The app starts again only where that takes nothing from anybody.
    fn go_on(&mut self, cx: &mut Context<Self>) {
        let is_free = Shell::is_at_rest(cx) && Hold::now(cx).is_none();
        // The new version is not asked again and again while it is not its turn.
        if self.has_ended || self.is_ready && !is_free {
            return;
        }
        match self.dialog.go_on(true) {
            Some(Next::StartAgain) if !is_free => {}
            next => self.follow(next, cx),
        }
    }

    fn follow(&mut self, next: Option<Next>, cx: &mut Context<Self>) {
        cx.notify();
        let Some((next, ways)) = next.zip(self.ways.as_ref()) else {
            return;
        };
        match next {
            Next::Work(work) => {
                // The worker is there as long as this is.
                let _ = ways.to_worker.try_send(work);
            }
            Next::StartAgain => {
                self.has_ended = true;
                match (ways.opens)(&OpenAt::now(cx)) {
                    Ok(()) => end(cx),
                    Err(error) => {
                        let what = say!("nook could not start again.");
                        ToldOf::wrong(what, error.to_string()).tell(None, cx);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
pub(crate) mod tests;
