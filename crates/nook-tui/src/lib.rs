//! The terminal UI of nook: a live board of the tasks of one project.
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
mod app;
mod asker;
mod canvas;
mod card;
mod closed;
mod daemon;
mod details;
mod dialog;
mod doc;
mod encode;
mod field;
mod form;
mod form_view;
mod input;
mod issues;
mod issues_view;
mod menu;
mod parts;
mod patch;
mod reader;
mod screen;
mod session;
mod talk;
mod talk_view;
mod terminal;
mod text;
mod theme;
mod view;

use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::{Duration, SystemTime};

use anyhow::{Context, bail};
use nook_client::Connection;
use nook_core::paths::NookDir;
use nook_core::project::ProjectName;
use ratatui::crossterm::event::{self, Event};
use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM};
use signal_hook::iterator::Signals;

use crate::app::{App, Update};
use crate::asker::{Answer, Ask};
use crate::reader::{Read, Wanted};
use crate::session::{Line, Sessions};
use crate::terminal::{Tui, give_back, is_taken, with_terminal};
use crate::theme::Theme;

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
    /// The daemon told something.
    Daemon(Update),
    /// Something that the details show was read.
    Read(Read),
    /// What the user asked for was done, or was refused.
    Answer(Answer),
    /// The way to the agent of the session with this number is open.
    Attached(u64, Line),
    /// Something came from the terminal of an agent.
    Session(session::Update),
    /// The process was asked to end.
    Leave,
    /// A thread has ended.
    Ended(String),
}

/// Shows the tasks of `project` on the terminal until the user leaves. The
/// tasks go on running.
///
/// `label` is the name of the project, and `connection` is a connection to the
/// daemon.
///
/// # Errors
///
/// Returns an error if the terminal cannot be used, or if a thread of the UI
/// ends. The terminal is restored in every case.
pub fn run(
    nook: &NookDir,
    project: ProjectName,
    label: &str,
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
        let (nook, project) = (nook.clone(), project.clone());
        move |sender| reader::serve(&nook, &project, &asked, &sender)
    });
    let (todo, work) = mpsc::channel();
    spawn("asker", &sender, {
        let (nook, project) = (nook.clone(), project.clone());
        move |sender| asker::serve(&nook, &project, &work, &sender)
    });
    spawn("daemon", &sender, {
        let (nook, project) = (nook.clone(), project.clone());
        move |sender| daemon::follow(&nook, &project, connection, &sender)
    });
    with_terminal(|terminal, keyboard| {
        spawn("input", &sender, |sender| {
            while let Ok(event) = event::read() {
                if sender.send(Message::Terminal(event)).is_err() {
                    return;
                }
            }
        });
        let sessions = Sessions::new(nook.clone(), project.clone(), sender);
        let mut app = App::new(label, project, theme);
        app.keyboard = keyboard;
        event_loop(terminal, app, sessions, &receiver, &asks, &todo)
    })
}

/// Starts a thread that reports to `sender` when it ends, however it ends.
fn spawn(
    name: &'static str,
    sender: &Sender<Message>,
    work: impl FnOnce(Sender<Message>) + Send + 'static,
) {
    let sender = sender.clone();
    thread::spawn(move || {
        let _ending = Ending {
            name,
            sender: sender.clone(),
        };
        work(sender);
    });
}

struct Ending {
    name: &'static str,
    sender: Sender<Message>,
}

impl Drop for Ending {
    fn drop(&mut self) {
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

fn event_loop(
    terminal: &mut Tui,
    mut app: App,
    mut sessions: Sessions,
    receiver: &Receiver<Message>,
    asks: &Sender<Option<Wanted>>,
    todo: &Sender<Ask>,
) -> anyhow::Result<()> {
    let mut asked = None;
    loop {
        if !is_taken() {
            bail!("the terminal was given back because a thread panicked");
        }
        terminal.draw(|frame| view::draw(&mut app, SystemTime::now(), frame))?;
        app.settle_talk();
        pass_on(&mut app, &mut sessions, todo);
        // Everything that is waiting is taken in before the next drawing.
        let mut messages = Vec::new();
        match receiver.recv_timeout(TICK) {
            Ok(message) => messages.push(message),
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => bail!("every thread of the UI ended"),
        }
        messages.extend(receiver.try_iter());
        app.clock = SystemTime::now();
        for message in messages {
            match message {
                Message::Terminal(event) => app.event(event),
                Message::Daemon(update) => app.daemon(update),
                Message::Read(read) => app.read(read),
                Message::Answer(answer) => app.answered(answer),
                Message::Attached(number, line) => sessions.attached(number, line),
                Message::Session(update) => {
                    sessions.taken(update.number);
                    app.session(update);
                }
                Message::Leave => app.leave = true,
                Message::Ended(what) => bail!(what),
            }
            if app.leave {
                // What was typed before still reaches the agent.
                pass_on(&mut app, &mut sessions, todo);
                return Ok(());
            }
        }
        pass_on(&mut app, &mut sessions, todo);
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
fn pass_on(app: &mut App, sessions: &mut Sessions, todo: &Sender<Ask>) {
    for command in app.to_session.drain(..) {
        sessions.run(command);
    }
    for ask in app.asks.drain(..) {
        // A thread that has ended is reported as a message.
        let _ = todo.send(ask);
    }
}
