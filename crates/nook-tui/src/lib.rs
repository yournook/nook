//! The terminal UI of nook: a live board of the tasks of each registered project.
//!
//! The UI is a client of the daemon, like the CLI. It reads the tasks from the
//! messages of a subscription and has no access to the event store, and it has
//! no rule about states: what a state means stays in `nook-core`.
//!
//! One loop on the main thread owns the state. Everything that happens comes to
//! it as a [`Message`] through one channel: what the terminal reports, what the
//! daemon tells, and that the user wants to leave. A thread that ends is
//! reported too, so that the UI ends with an error and does not hang.

mod action;
mod agree;
mod agree_view;
mod app;
mod asked;
mod asker;
mod canvas;
mod card;
#[cfg(test)]
mod clicks;
mod clipboard;
mod closed;
mod daemon;
mod details;
mod dialog;
mod doc;
mod encode;
mod field;
mod form;
mod form_view;
mod help;
mod help_view;
mod input;
mod issues;
mod issues_view;
mod last;
mod late_answer;
mod menu;
mod motion;
mod new_project;
mod new_project_view;
mod notify;
mod number;
mod parts;
mod patch;
mod preview;
mod project_form;
mod project_form_view;
mod projects;
mod projects_view;
mod reader;
mod relations;
mod review;
mod review_view;
mod said;
mod schedule;
mod schedule_view;
mod screen;
mod select;
mod session;
mod space;
mod talk;
mod talk_changes;
mod talk_view;
mod terminal;
mod text;
mod theme;
mod trial;
mod ui;
mod usage;
mod view;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use anyhow::{Context, bail};
use jiff::tz::TimeZone;
use nook_client::{Connection, TrialStopper};
use nook_core::config::{Settings, home_settings};
use nook_core::paths::{NookDir, nook_dir};
use nook_core::project::{ProjectName, Registry};
use nook_core::protocol::TrialProgress;
use nook_core::usage::Usage;
use ratatui::crossterm::event::Event;
use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM};
use signal_hook::iterator::Signals;

use crate::app::{App, Bottom, Update};
use crate::asker::{Answer, Ask};
use crate::clipboard::Clipboard;
use crate::daemon::OtherVersion;
use crate::late_answer::{Events, next_event};
use crate::notify::Notifier;
use crate::reader::{Read, Wanted};
use crate::session::{Line, Sessions};
use crate::space::{Spaces, ToFollow};
use crate::terminal::{Tui, give_back, is_taken, with_terminal};
use crate::theme::Theme;
use crate::trial::Trials;

/// How long the loop waits for a message before it draws again, so that the
/// ages of the tasks move.
const TICK: Duration = Duration::from_secs(1);

/// How long the UI has to end after a signal. It is more than the 2 s that
/// crossterm waits for a terminal that does not tell what its keyboard can do.
const LEAVE_WITHIN: Duration = Duration::from_secs(3);

/// Everything that makes the UI do something.
#[derive(Debug)]
enum Message {
    /// Something happened in the terminal.
    Terminal(Event),
    /// The daemon told something about the project of the space with this number.
    Daemon(u64, Update),
    /// What the daemon knows of the usage of each kind of agent, or `None` if it is gone.
    Usage(Option<Vec<Usage>>),
    /// Something that the details show was read.
    Read(Read),
    /// What the user asked for was done, or was refused.
    Answer(Answer),
    /// The way to the agent of the session with this number is open.
    Attached(u64, Line),
    /// Something came from the terminal of an agent.
    Session(session::Update),
    /// The trial of the gates with this number can be stopped with this.
    TrialStarted(u64, TrialStopper),
    /// How it goes, or why nothing more comes from it.
    Trial(u64, Result<TrialProgress, String>),
    /// The process was asked to end.
    Leave,
    /// A thread has ended.
    Ended(String),
}

/// What the directory in which the user starts the UI is to nook.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Start {
    /// It is in the repository of this project.
    Project(ProjectName),
    /// It is in a repository that is not registered, whose working tree has this
    /// root.
    Unregistered(PathBuf),
    /// It is in no repository that nook can use.
    Elsewhere,
}

/// Shows the tasks of every project of `registry` on the terminal until the user
/// leaves. The tasks go on running.
///
/// It begins with the board of the project of `start`, or else with the one that was
/// open last, or else with the first one. `connection` is a connection to the daemon,
/// which follows that project. The other projects connect on their own.
///
/// # Errors
///
/// Returns an error if the terminal cannot be used, or if a thread of the UI
/// ends. The terminal is restored in every case.
pub fn run(
    nook: &NookDir,
    registry: &Registry,
    start: Start,
    connection: Connection,
) -> anyhow::Result<()> {
    let theme = Theme::detect(
        std::env::var_os("NO_COLOR").as_deref(),
        std::env::var_os("TERM").as_deref(),
        std::env::var_os("COLORTERM").as_deref(),
    );
    let (sender, receiver) = mpsc::channel();
    let mut signals =
        Signals::new([SIGTERM, SIGHUP, SIGINT]).context("could not listen for signals")?;
    spawn("signal", &sender, move |sender| {
        if signals.forever().next().is_some() {
            let _ = sender.send(Message::Leave);
            // crossterm never returns from a question to a terminal that is
            // gone, so the loop that takes the message may never start.
            thread::sleep(LEAVE_WITHIN);
            give_back();
            std::process::exit(1);
        }
    });
    let (asks, asked) = mpsc::channel();
    spawn("reader", &sender, {
        let nook = nook.clone();
        move |sender| reader::serve(&nook, &asked, &sender)
    });
    let (todo, work) = mpsc::channel();
    spawn("asker", &sender, {
        let nook = nook.clone();
        move |sender| asker::serve(&nook, &work, &sender)
    });
    let mut spaces = Spaces::new();
    for project in registry.in_order_added() {
        let label = registry.label(&project);
        spaces.insert(&project, label);
    }
    let (first, unregistered) = match start {
        Start::Project(project) => (Some(project), None),
        Start::Unregistered(folder) => (last::load(nook), Some(folder)),
        Start::Elsewhere => (last::load(nook), None),
    };
    // If that project is gone, the first one stays shown.
    if let Some(project) = first {
        spaces.show(&project);
    }
    let followers = Followers {
        nook: nook.clone(),
        other_version: Arc::new(OtherVersion::default()),
        sender: sender.clone(),
    };
    let mut connection = Some(connection);
    for space in spaces.iter() {
        // The given connection is for the shown project, and the others connect at
        // once.
        let first = connection.take_if(|_| space.number == spaces.shown().number);
        followers.start(space.to_follow(), first);
    }
    spawn_to_end_for_good("usage", &sender, {
        let (nook, other_version) = (nook.clone(), Arc::clone(&followers.other_version));
        move |sender| daemon::watch_usage(&nook, &other_version, &sender)
    });
    with_terminal(|terminal, keyboard| {
        spawn("input", &sender, |sender| {
            let mut events = Events::new(next_event);
            while let Ok(event) = events.read() {
                if sender.send(Message::Terminal(event)).is_err() {
                    return;
                }
            }
        });
        let long = Long {
            sessions: Sessions::new(nook.clone(), sender.clone()),
            trials: Trials::new(nook.clone(), sender),
        };
        let mut app = App::new(spaces, theme);
        app.keyboard = keyboard;
        app.home = home();
        app.zone = TimeZone::system();
        if let Some(folder) = unregistered {
            app.started_in_unregistered(folder);
        }
        let in_tmux = notify::is_tmux(
            std::env::var_os("TMUX").as_deref(),
            std::env::var_os("TERM").as_deref(),
        );
        let settings = home_settings(nook).unwrap_or_else(|error| {
            app.bottom = Bottom::Wrong(error.to_string());
            Settings::default()
        });
        app.notifier = Notifier::new(settings.notify, in_tmux);
        app.clipboard = Clipboard::new(settings.clipboard, in_tmux);
        app.has_motion = settings.screen.motion;
        event_loop(terminal, app, long, &receiver, (&asks, &todo), &followers)
    })
}

/// The home directory, found as the data directory is: `nook-core` has the one rule
/// for it.
fn home() -> Option<PathBuf> {
    let dir = nook_dir().ok()?;
    dir.parent().map(Path::to_path_buf)
}

/// The connections that stay open while the user does something.
struct Long {
    sessions: Sessions,
    trials: Trials,
}

/// What starts the thread that follows the project of a space, at the start and for
/// each project that is added later.
struct Followers {
    nook: NookDir,
    /// What the threads of all projects share.
    other_version: Arc<OtherVersion>,
    sender: Sender<Message>,
}

impl Followers {
    /// Follows the project of `space` on `first`, or on a connection of its own.
    fn start(&self, space: ToFollow, first: Option<Connection>) {
        let (nook, other_version) = (self.nook.clone(), Arc::clone(&self.other_version));
        spawn_to_end_for_good("daemon", &self.sender, move |sender| {
            daemon::follow(&nook, &space, first, &other_version, &sender);
        });
    }
}

/// Starts a thread that reports to `sender` when it ends, however it ends.
fn spawn(
    name: &'static str,
    sender: &Sender<Message>,
    work: impl FnOnce(Sender<Message>) + Send + 'static,
) {
    start(name, sender, false, work);
}

/// Starts a thread that may end for good, which is not a failure. It reports only
/// that it panicked.
fn spawn_to_end_for_good(
    name: &'static str,
    sender: &Sender<Message>,
    work: impl FnOnce(Sender<Message>) + Send + 'static,
) {
    start(name, sender, true, work);
}

fn start(
    name: &'static str,
    sender: &Sender<Message>,
    may_end: bool,
    work: impl FnOnce(Sender<Message>) + Send + 'static,
) {
    let sender = sender.clone();
    thread::spawn(move || {
        let _ending = Ending {
            name,
            may_end,
            sender: sender.clone(),
        };
        work(sender);
    });
}

struct Ending {
    name: &'static str,
    /// Whether the thread may end without a report. A panic is reported.
    may_end: bool,
    sender: Sender<Message>,
}

impl Drop for Ending {
    fn drop(&mut self) {
        if self.may_end && !thread::panicking() {
            return;
        }
        let how = if thread::panicking() {
            "panicked"
        } else {
            "ended"
        };
        // The loop may be gone.
        let _ = self
            .sender
            .send(Message::Ended(format!("the {} thread {how}", self.name)));
    }
}

/// How long the loop waits for a message before it goes on: a [`TICK`], or less if
/// something has to happen earlier.
fn patience(app: &App, now: Instant) -> Duration {
    let earlier = [
        app.notifier.time_left(now),
        app.selects_again_in(),
        app.turns_in,
        app.message_goes_in(),
    ];
    earlier.into_iter().flatten().fold(TICK, Duration::min)
}

fn event_loop(
    terminal: &mut Tui,
    mut app: App,
    mut long: Long,
    receiver: &Receiver<Message>,
    (asks, todo): (&Sender<Option<Wanted>>, &Sender<Ask>),
    followers: &Followers,
) -> anyhow::Result<()> {
    let mut asked = None;
    loop {
        if !is_taken() {
            bail!("the terminal was given back because a thread panicked");
        }
        terminal.draw(|frame| view::draw(&mut app, SystemTime::now(), frame))?;
        app.settle_talk();
        app.settle_selection();
        pass_on(&mut app, &mut long, todo, followers);
        // Everything that is waiting is taken in before the next drawing.
        let mut messages = Vec::new();
        match receiver.recv_timeout(patience(&app, Instant::now())) {
            Ok(message) => messages.push(message),
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => bail!("every thread of the UI ended"),
        }
        messages.extend(receiver.try_iter());
        app.clock = SystemTime::now();
        for message in messages {
            match message {
                Message::Terminal(event) => app.event(event),
                Message::Daemon(number, update) => app.daemon(number, update),
                Message::Usage(usage) => app.usage = usage,
                Message::Read(read) => app.read(read),
                Message::Answer(answer) => app.answered(answer),
                Message::Attached(number, line) => long.sessions.attached(number, line),
                Message::Session(update) => {
                    long.sessions.taken(update.number);
                    app.session(update);
                }
                Message::TrialStarted(number, stopper) => long.trials.started(number, stopper),
                Message::Trial(number, got) => app.trial(number, got),
                Message::Leave => app.leave = true,
                Message::Ended(what) => bail!(what),
            }
            if app.leave {
                // What was typed before still reaches the agent.
                pass_on(&mut app, &mut long, todo, followers);
                return Ok(());
            }
        }
        app.go_on_selecting();
        pass_on(&mut app, &mut long, todo, followers);
        if let Some(bytes) = app.clipboard.take() {
            terminal.backend_mut().send(&bytes)?;
        }
        if let Some(bytes) = app.notifier.due(&app.spaces, Instant::now(), app.clock) {
            terminal.backend_mut().send(&bytes)?;
        }
        let wanted = app.wanted();
        if wanted != asked {
            let _ = asks.send(wanted.clone());
            asked = wanted;
        }
    }
}

#[cfg(test)]
mod fixtures;
#[cfg(test)]
mod golden;
#[cfg(test)]
mod picture;

/// Has the threads do what the app wants.
fn pass_on(app: &mut App, long: &mut Long, todo: &Sender<Ask>, followers: &Followers) {
    if let Some(project) = app.newly_open() {
        last::save(&followers.nook, &project);
    }
    for command in app.to_session.drain(..) {
        long.sessions.run(command);
    }
    for command in app.to_trial.drain(..) {
        long.trials.run(command);
    }
    for space in app.to_follow.drain(..) {
        followers.start(space, None);
    }
    for ask in app.asks.drain(..) {
        // A thread that has ended is reported as a message.
        let _ = todo.send(ask);
    }
}
