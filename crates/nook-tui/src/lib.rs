//! The terminal UI of nook: a live board of the tasks of each registered project.
//!
//! The UI is a client of the daemon, like the CLI. It has no access to the event store and no rule
//! about states, which stay in `nook-core`.
//!
//! One loop on the main thread owns the state. Everything that happens comes to it as a [`Message`]
//! through one channel, also that a thread has ended, so that the UI ends with an error and does
//! not hang.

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
mod new_version;
mod new_version_view;
mod no_resume;
mod notice;
mod notify;
mod pace;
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
mod settings_view;
mod settings_window;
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
mod ui;
mod ui_file;
mod unheard;
mod update_base;
mod usage;
mod view;
mod waits;

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use anyhow::{Context, bail};
use nook_client::at_login::AtLogin;
use nook_client::clock::TimeZone;
use nook_client::update::{News, Program, Told, Watch, Work};
use nook_client::{Address, Connection};
use nook_protocol::account::AccountList;
use nook_protocol::config::Notify;
use nook_protocol::paths::NookDir;
use nook_protocol::protocol::{ListedProject, Place, ProjectList};
use nook_protocol::usage::Usage;
use ratatui::crossterm::event::Event;
use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM};
use signal_hook::iterator::Signals;

use crate::app::{App, Update};
use crate::asker::{Answer, Ask};
use crate::clipboard::Clipboard;
use crate::daemon::{Access, Accesses, Follower};
use crate::late_answer::{Events, next_event};
use crate::machine::{MachineId, Machines};
use crate::new_version::{NewVersion, OpenAt};
use crate::notify::Notifier;
use crate::pace::Pace;
use crate::reader::{Read, Wanted};
use crate::session::{Line, Sessions};
use crate::space::Spaces;
use crate::terminal::{Tui, give_back, is_taken, with_terminal};
use crate::theme::Theme;
use nook_client::ui_settings::{self, Look, Settings, Switches};

pub use crate::new_version::Again;

/// After this long without a message the loop draws again, so that the ages of the tasks move.
const TICK: Duration = Duration::from_secs(1);

/// After a signal. It is more than the 2 s that crossterm waits for a terminal that does not tell
/// what its keyboard can do.
const LEAVE_WITHIN: Duration = Duration::from_secs(3);

#[derive(Debug)]
enum Message {
    Terminal(Event),
    Daemon(u64, Update),
    /// `None` if the daemon of this machine is gone.
    Usage(MachineId, Option<(Vec<Usage>, AccountList)>),
    Projects(MachineId, ProjectList),
    Read(Read),
    Answer(Answer),
    Attached(u64, Line),
    Session(session::Update),
    Settings(Look),
    /// What is known of newer versions of nook.
    News(News),
    /// What became of what the dialog about an update asked for.
    Told(Told),
    Leave,
    Ended(String),
}

/// The tasks go on running after the user leaves. `address` says where their daemon is, and `nook`
/// has the settings of this machine.
///
/// It begins with the board of the project in whose repository the user is, or else with the one
/// that was open last, or else with that of the first project. If the program before this one was
/// updated, `open_at` is where that ended, and it begins there.
///
/// The terminal is restored in every case. If it returns a program, that takes the place of this
/// process.
pub fn run(
    nook: &NookDir,
    address: &Address,
    list: ProjectList,
    connection: Connection,
    open_at: Option<&str>,
) -> anyhow::Result<Option<Again>> {
    // Before an update can put another one there.
    let program = Program::own()?;
    let open_at = open_at.map(OpenAt::read);
    let shown_last = last::file(nook, address);
    let theme = Theme::detect(
        std::env::var_os("NO_COLOR").as_deref(),
        std::env::var_os("TERM").as_deref(),
        std::env::var_os("COLORTERM").as_deref(),
    );
    let (sender, receiver) = mpsc::channel();
    leave_at_a_signal(&sender)?;
    let mut machines = Machines::default();
    let machine = machines.add(address.into(), list.home);
    let access = Access::new(machine, address);
    let accesses = Accesses::from([(machine, access.clone())]);
    let readers = Readers::from([(machine, follow_machine(access.clone(), &sender))]);
    let (todo, work) = mpsc::channel();
    spawn("asker", &sender, {
        let accesses = accesses.clone();
        move |sender| asker::serve(&accesses, &work, &sender)
    });
    let mut spaces = Spaces::new(machine);
    for ListedProject { project, label } in list.projects {
        spaces.insert(machine, &project, label);
    }
    spaces.take_groups(machine, &list.groups);
    let (here, unregistered) = match list.place {
        Place::Project(project) => (Some(project), None),
        Place::Unregistered(folder) => (None, Some(folder)),
        Place::Elsewhere => (None, None),
    };
    let saved = last::load(&shown_last);
    match open_at.as_ref().and_then(|at| at.last(saved.as_ref())) {
        Some(before) => spaces.begin(machine, None, Some(&before)),
        None => spaces.begin(machine, here.as_ref(), saved.as_ref()),
    }
    let follower = Follower::new(access);
    follower.fit(&spaces);
    let on_machines = OnMachines {
        last: BTreeMap::from([(machine, shown_last)]),
        accesses: accesses.clone(),
        followers: vec![follower.clone()],
    };
    spawn_to_end_for_good("daemon", &sender, move |sender| {
        follower.run(connection, &sender);
    });
    // The settings belong to the person in front of the screen, so they are from this machine, also
    // if the daemon is on another one.
    let look = ui_settings::look(nook);
    spawn("settings", &sender, {
        let (nook, look) = (nook.clone(), look.clone());
        move |sender| {
            let tell = |now| sender.send(Message::Settings(now)).is_ok();
            ui_settings::watch(&nook, look, tell);
        }
    });
    let to_worker = follow_versions(nook, &program, address, &sender);
    let open_at = with_terminal(|terminal, keyboard| {
        spawn("input", &sender, |sender| {
            let mut events = Events::new(next_event);
            while let Ok(event) = events.read() {
                if sender.send(Message::Terminal(event)).is_err() {
                    return;
                }
            }
        });
        let long = Long {
            sessions: Sessions::new(accesses.clone(), sender.clone()),
            sign_ins: Sessions::new(accesses, sender),
        };
        let mut app = App::new(spaces, machines, theme);
        // No card is chosen yet, so writing it again would lose whose card was chosen.
        app.told_open = saved.map(|last| (machine, last));
        app.keyboard = keyboard;
        app.zone = TimeZone::system();
        *app.new_version = NewVersion::new(program.can_be_replaced);
        if let Some(at) = &open_at {
            app.begin_at(machine, at);
        } else if let Some(folder) = unregistered {
            app.started_in_unregistered(machine, folder);
        }
        let in_tmux = notify::is_tmux(
            std::env::var_os("TMUX").as_deref(),
            std::env::var_os("TERM").as_deref(),
        );
        app.notifier = Notifier::new(Notify::default(), in_tmux);
        app.clipboard = Clipboard::new(in_tmux);
        app.speaks = nook_words::choose;
        app.begin_with_settings(&look);
        let own = Own::new(nook, to_worker);
        event_loop(
            terminal,
            app,
            long,
            &receiver,
            (&readers, &todo, &own),
            &on_machines,
        )
    })?;
    Ok(open_at.map(|open_at| Again::new(program, open_at)))
}

fn leave_at_a_signal(sender: &Sender<Message>) -> anyhow::Result<()> {
    let mut signals =
        Signals::new([SIGTERM, SIGHUP, SIGINT]).context("could not listen for signals")?;
    spawn("signal", sender, move |sender| {
        if signals.forever().next().is_some() {
            let _ = sender.send(Message::Leave);
            // crossterm never returns from a question to a terminal that is
            // gone, so the loop that takes the message may never start.
            thread::sleep(LEAVE_WITHIN);
            give_back();
            std::process::exit(1);
        }
    });
    Ok(())
}

type Readers = BTreeMap<MachineId, Sender<Option<Wanted>>>;

/// Those that there are once for each machine. Returns what asks the reader.
fn follow_machine(access: Access, sender: &Sender<Message>) -> Sender<Option<Wanted>> {
    let (asks, asked) = mpsc::channel();
    spawn("reader", sender, {
        let access = access.clone();
        move |sender| reader::serve(&access, &asked, &sender, reader::PAUSE)
    });
    spawn_to_end_for_good("usage", sender, {
        let access = access.clone();
        move |sender| daemon::watch_usage(&access, &sender)
    });
    spawn_to_end_for_good("projects", sender, move |sender| {
        daemon::watch_projects(&access, &sender);
    });
    asks
}

/// They stay open while the user does something.
struct Long {
    sessions: Sessions,
    /// A conversation can be open behind a sign-in.
    sign_ins: Sessions,
}

impl Long {
    fn sessions_of(&mut self, number: u64) -> &mut Sessions {
        if self.sign_ins.has(number) {
            &mut self.sign_ins
        } else {
            &mut self.sessions
        }
    }
}

/// What is on the machine of the person, also if the daemon is on another one.
struct Own {
    switches: Switches,
    to_worker: Sender<Work>,
}

impl Own {
    fn new(nook: &NookDir, to_worker: Sender<Work>) -> Self {
        let switches = Switches {
            nook: nook.clone(),
            at_login: AtLogin::own(nook),
        };
        Self {
            switches,
            to_worker,
        }
    }
}

struct OnMachines {
    last: BTreeMap<MachineId, PathBuf>,
    accesses: Accesses,
    followers: Vec<Follower>,
}

/// Returns what updates the `program` of this process.
fn follow_versions(
    nook: &NookDir,
    program: &Program,
    address: &Address,
    sender: &Sender<Message>,
) -> Sender<Work> {
    let watch = Watch::new(nook.clone(), program.clone());
    spawn("version", sender, |sender| {
        new_version::watch(watch, &sender);
    });
    let (to_worker, asked) = mpsc::channel();
    let worker = new_version::worker(nook, program, address);
    spawn("update", sender, move |sender| {
        new_version::serve(&worker, &asked, &sender);
    });
    to_worker
}

/// It reports to `sender` however it ends.
fn spawn(
    name: &'static str,
    sender: &Sender<Message>,
    work: impl FnOnce(Sender<Message>) + Send + 'static,
) {
    start(name, sender, false, work);
}

/// That it ends is no failure. It reports only that it panicked.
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
    /// Without a report. A panic is always reported.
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

/// A [`TICK`], or less if something has to happen earlier.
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

/// Returns where the program in the new version begins, if the UI ends for that.
fn event_loop(
    terminal: &mut Tui,
    mut app: App,
    mut long: Long,
    receiver: &Receiver<Message>,
    (readers, todo, own): (&Readers, &Sender<Ask>, &Own),
    on_machines: &OnMachines,
) -> anyhow::Result<Option<String>> {
    let mut asked = None;
    let mut pace = Pace::new(Instant::now());
    // How long the next drawing still waits for more output of an agent.
    let mut held = Duration::ZERO;
    loop {
        if !is_taken() {
            bail!("the terminal was given back because a thread panicked");
        }
        if held.is_zero() {
            for access in on_machines.accesses.values() {
                app.machines[access.id].waits = access.waits.notable(Instant::now());
            }
            terminal.draw(|frame| view::draw(&mut app, SystemTime::now(), frame))?;
            pace.drawn(Instant::now());
            app.settle_talk();
            app.settle_sign_in();
            app.settle_selection();
            pass_on(&mut app, &mut long, todo, on_machines);
        }
        // Everything that is waiting is taken in before the next drawing.
        let mut messages = Vec::new();
        let within = patience(&app, Instant::now());
        let within = if held.is_zero() {
            within
        } else {
            within.min(held)
        };
        match receiver.recv_timeout(within) {
            Ok(message) => messages.push(message),
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => bail!("every thread of the UI ended"),
        }
        messages.extend(receiver.try_iter());
        held = pace.hold(&messages, Instant::now());
        app.clock = SystemTime::now();
        for message in messages {
            match message {
                Message::Terminal(event) => app.event(event),
                Message::Daemon(number, update) => app.daemon(number, update),
                Message::Usage(machine, Some((usage, accounts))) => {
                    let on = &mut app.machines[machine];
                    (on.usage, on.accounts) = (Some(usage), accounts);
                    // They can say the account of each run now, or not anymore.
                    app.settle_details();
                }
                Message::Usage(machine, None) => app.machines[machine].usage = None,
                Message::Projects(machine, list) => app.projects_told(machine, &list),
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
                Message::Settings(look) => app.settings_changed(&look),
                Message::News(news) => app.update_told(|dialog| dialog.looked(news)),
                Message::Told(told) => app.update_told(|dialog| dialog.told(told)),
                Message::Leave => app.leave = true,
                Message::Ended(what) => bail!(what),
            }
            if app.leave {
                break;
            }
        }
        if !app.leave {
            app.go_on_updating();
        }
        for change in std::mem::take(&mut app.settings_window.changes) {
            app.settings_saved(Settings::save(&own.switches.nook, &app.settings, &change));
        }
        app.settle_switches(&own.switches);
        for work in app.new_version.to_worker.drain(..) {
            // A thread that has ended is reported as a message.
            let _ = own.to_worker.send(work);
        }
        if app.leave {
            // What was typed before still reaches the agent.
            pass_on(&mut app, &mut long, todo, on_machines);
            if let Some((machine, before, last)) = app.open_at_the_end() {
                last::replace(&on_machines.last[&machine], before, &last);
            }
            return Ok(app.starts_again_at());
        }
        app.go_on_selecting();
        pass_on(&mut app, &mut long, todo, on_machines);
        if let Some(bytes) = app.clipboard.take() {
            terminal.backend_mut().send(&bytes)?;
        }
        if let Some(bytes) = app.due(Instant::now()) {
            terminal.backend_mut().send(&bytes)?;
        }
        let wanted = app.wanted();
        if wanted != asked {
            ask_to_read(readers, asked.as_ref(), wanted.as_ref());
            asked = wanted;
        }
    }
}

/// If the one of `before` is another machine, nothing of that is wanted anymore.
fn ask_to_read(readers: &Readers, before: Option<&Wanted>, wanted: Option<&Wanted>) {
    let of = |it: Option<&Wanted>| it.map(|it| it.project.machine);
    if let Some(machine) = of(before).filter(|_| of(before) != of(wanted)) {
        let _ = readers[&machine].send(None);
    }
    if let Some(wanted) = wanted {
        let _ = readers[&wanted.project.machine].send(Some(wanted.clone()));
    }
}

#[cfg(test)]
mod fixtures;
#[cfg(test)]
mod golden;

fn pass_on(app: &mut App, long: &mut Long, todo: &Sender<Ask>, on_machines: &OnMachines) {
    if let Some((machine, last)) = app.newly_open() {
        last::save(&on_machines.last[&machine], &last);
    }
    for command in app.to_session.drain(..) {
        long.sessions.run(command);
    }
    for command in app.to_sign_in.drain(..) {
        long.sign_ins.run(command);
    }
    for follower in &on_machines.followers {
        follower.fit(&app.spaces);
    }
    for ask in app.asks.drain(..) {
        // A thread that has ended is reported as a message.
        let _ = todo.send(ask);
    }
}
