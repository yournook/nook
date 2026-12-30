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

mod accounts;
mod action;
mod agree;
mod agree_view;
mod app;
mod asked;
mod asker;
mod by_hand;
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
mod group_form;
mod group_task;
mod help;
mod help_view;
mod input;
mod issues;
mod issues_view;
mod keys;
mod last;
mod late_answer;
mod lead_talk;
mod lead_view;
mod machine;
mod menu;
mod motion;
mod new_project;
mod new_project_view;
mod no_resume;
mod notice;
mod notify;
mod parts;
mod patch;
mod preview;
mod project_form;
mod project_form_view;
mod project_group;
mod projects;
mod projects_view;
mod prompt_form;
mod reader;
mod relations;
mod resume;
mod resume_view;
mod said;
mod schedule;
mod schedule_view;
mod screen;
mod second_key;
mod select;
mod session;
mod sign_in;
mod space;
mod talk;
mod talk_changes;
mod talk_to;
mod talk_view;
mod terminal;
mod text;
mod theme;
mod then;
mod trial;
mod ui;
mod ui_file;
pub mod ui_settings;
mod usage;
mod view;
mod waits;

use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use anyhow::{Context, bail};
use nook_client::clock::TimeZone;
use nook_client::{Address, Connection, TrialStopper};
use nook_protocol::account::AccountList;
use nook_protocol::config::Notify;
use nook_protocol::paths::NookDir;
use nook_protocol::protocol::{ListedProject, Place, ProjectList, TrialProgress};
use nook_protocol::usage::Usage;
use ratatui::crossterm::event::Event;
use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM};
use signal_hook::iterator::Signals;

use crate::app::{App, Update};
use crate::asker::{Answer, Ask};
use crate::clipboard::Clipboard;
use crate::daemon::Access;
use crate::late_answer::{Events, next_event};
use crate::notify::Notifier;
use crate::reader::{Read, Wanted};
use crate::session::{Line, Sessions};
use crate::space::{Spaces, ToFollow};
use crate::terminal::{Tui, give_back, is_taken, with_terminal};
use crate::theme::Theme;
use crate::trial::Trials;
use crate::ui_settings::{Look, OldPlace};

/// How long the loop waits for a message before it draws again, so that the
/// ages of the tasks move.
const TICK: Duration = Duration::from_secs(1);

/// How long the UI has to end after a signal. It is more than the 2 s that
/// crossterm waits for a terminal that does not tell what its keyboard can do.
const LEAVE_WITHIN: Duration = Duration::from_secs(3);

/// Reads the settings of the screen in `~/.nook/nook.toml`, for which everything else in that file
/// has to be read too.
pub type ReadOldPlace = fn(&NookDir) -> OldPlace;

/// Everything that makes the UI do something.
#[derive(Debug)]
enum Message {
    /// Something happened in the terminal.
    Terminal(Event),
    /// The daemon told something about the project of the space with this number.
    Daemon(u64, Update),
    /// What the daemon knows of the usage of each account, and the accounts, or `None` if it is
    /// gone.
    Usage(Option<(Vec<Usage>, AccountList)>),
    /// The projects and the groups that there are now.
    Projects(ProjectList),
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
    /// The file with the settings of the screen has changed to this, and what the old place has.
    Settings(Look, OldPlace),
    /// The process was asked to end.
    Leave,
    /// A thread has ended.
    Ended(String),
}

/// Shows the tasks of every project of `list` on the terminal until the user leaves. The
/// tasks go on running. `address` says where their daemon is, and `nook` has the settings of
/// this machine, the old ones of which `old_place` reads.
///
/// It begins with the board of the project in whose repository the user is, or else with the
/// one that was open last, of a project or a group, or else with that of the first
/// project. `connection` is a connection to the daemon, which follows that project. The other
/// projects connect on their own.
///
/// # Errors
///
/// Returns an error if the terminal cannot be used, or if a thread of the UI
/// ends. The terminal is restored in every case.
pub fn run(
    nook: &NookDir,
    old_place: ReadOldPlace,
    address: &Address,
    list: ProjectList,
    connection: Connection,
) -> anyhow::Result<()> {
    let shown_last = last::file(nook, address);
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
    let access = Access::new(address);
    let (asks, asked) = mpsc::channel();
    spawn("reader", &sender, {
        let access = access.clone();
        move |sender| reader::serve(&access, &asked, &sender, reader::PAUSE)
    });
    let (todo, work) = mpsc::channel();
    spawn("asker", &sender, {
        let access = access.clone();
        move |sender| asker::serve(&access, &work, &sender)
    });
    let mut spaces = Spaces::new();
    for ListedProject { project, label } in list.projects {
        spaces.insert(&project, label);
    }
    spaces.take_groups(&list.groups);
    let (here, unregistered) = match list.place {
        Place::Project(project) => (Some(project), None),
        Place::Unregistered(folder) => (None, Some(folder)),
        Place::Elsewhere => (None, None),
    };
    let saved = last::load(&shown_last);
    spaces.begin(here.as_ref(), saved.as_ref());
    let followers = Followers {
        last: shown_last,
        access: access.clone(),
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
        let access = access.clone();
        move |sender| daemon::watch_usage(&access, &sender)
    });
    spawn_to_end_for_good("projects", &sender, {
        let access = access.clone();
        move |sender| daemon::watch_projects(&access, &sender)
    });
    // The settings belong to the person in front of the screen, so they are from this machine, also
    // if the daemon is on another one.
    let look = ui_settings::look(nook);
    spawn("settings", &sender, {
        let (nook, look) = (nook.clone(), look.clone());
        move |sender| ui_file::watch(&nook, old_place, look, &sender)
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
            sessions: Sessions::new(access.clone(), sender.clone()),
            sign_ins: Sessions::new(access.clone(), sender.clone()),
            trials: Trials::new(access, sender),
        };
        let mut app = App::new(spaces, theme);
        // No card is chosen yet, so writing it again would lose whose card was chosen.
        app.told_open = saved;
        app.keyboard = keyboard;
        app.home = list.home;
        app.machine = address.into();
        app.zone = TimeZone::system();
        if let Some(folder) = unregistered {
            app.started_in_unregistered(folder);
        }
        let in_tmux = notify::is_tmux(
            std::env::var_os("TMUX").as_deref(),
            std::env::var_os("TERM").as_deref(),
        );
        app.notifier = Notifier::new(Notify::default(), in_tmux);
        app.clipboard = Clipboard::new(in_tmux);
        app.begin_with_settings(&look, old_place(nook));
        event_loop(terminal, app, long, &receiver, (&asks, &todo), &followers)
    })
}

/// The connections that stay open while the user does something.
struct Long {
    sessions: Sessions,
    /// Of its own, because a conversation can be open behind a sign-in.
    sign_ins: Sessions,
    trials: Trials,
}

impl Long {
    /// Where the session with this number belongs.
    fn sessions_of(&mut self, number: u64) -> &mut Sessions {
        if self.sign_ins.has(number) {
            &mut self.sign_ins
        } else {
            &mut self.sessions
        }
    }
}

/// What starts the thread that follows the project of a space, at the start and for
/// each project that is added later.
struct Followers {
    /// The file with what was open last.
    last: PathBuf,
    access: Access,
    sender: Sender<Message>,
}

impl Followers {
    /// Follows the project of `space` on `first`, or on a connection of its own.
    fn start(&self, space: ToFollow, first: Option<Connection>) {
        let access = self.access.clone();
        spawn_to_end_for_good("daemon", &self.sender, move |sender| {
            daemon::follow(&access, &space, first, &sender);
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
        // Once it is due, there is nothing to wait for.
        app.list_reads_in().filter(|left| !left.is_zero()),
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
        app.waits = followers.access.waits.notable(Instant::now());
        terminal.draw(|frame| view::draw(&mut app, SystemTime::now(), frame))?;
        app.settle_talk();
        app.settle_sign_in();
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
                Message::Usage(Some((usage, accounts))) => {
                    (app.usage, app.accounts) = (Some(usage), accounts);
                    // They can say the account of each run now, or not anymore.
                    app.settle_details();
                }
                Message::Usage(None) => app.usage = None,
                Message::Projects(list) => app.projects_told(&list),
                Message::Read(read) => app.read(read),
                Message::Answer(answer) => app.answered(answer),
                Message::Attached(number, line) => {
                    long.sessions_of(number).attached(number, line);
                }
                Message::Session(update) => {
                    long.sessions_of(update.number).taken(update.number);
                    if let Some(update) = app.sign_in_said(update) {
                        app.session(update);
                    }
                }
                Message::TrialStarted(number, stopper) => long.trials.started(number, stopper),
                Message::Trial(number, got) => app.trial(number, got),
                Message::Settings(look, old) => app.settings_changed(&look, old),
                Message::Leave => app.leave = true,
                Message::Ended(what) => bail!(what),
            }
            if app.leave {
                // What was typed before still reaches the agent.
                pass_on(&mut app, &mut long, todo, followers);
                if let Some((before, last)) = app.open_at_the_end() {
                    last::replace(&followers.last, before, &last);
                }
                return Ok(());
            }
        }
        app.go_on_selecting();
        pass_on(&mut app, &mut long, todo, followers);
        if let Some(bytes) = app.clipboard.take() {
            terminal.backend_mut().send(&bytes)?;
        }
        if let Some(bytes) = app.due(Instant::now()) {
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

/// Has the threads do what the app wants.
fn pass_on(app: &mut App, long: &mut Long, todo: &Sender<Ask>, followers: &Followers) {
    if let Some(last) = app.newly_open() {
        last::save(&followers.last, &last);
    }
    for command in app.to_session.drain(..) {
        long.sessions.run(command);
    }
    for command in app.to_sign_in.drain(..) {
        long.sign_ins.run(command);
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
