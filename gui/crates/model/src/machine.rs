//! Follows one daemon. Two connections do that, one for the list of projects and one for the news of
//! all of them, and a third one for the usage if an app shows it. They are closed and opened
//! together. Each request has a connection of its own.

use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use nook_client::{Attempt, Connection, START_TIMEOUT, attempt_over};
use nook_protocol::protocol::PROTOCOL_VERSION;
use nook_words::say;

use crate::ask::Failure;
use crate::clean::one_line;
use crate::open::{Carrier, NoWay, Open};
use crate::snapshot::{Link, MachineId, Older, Snapshot};

mod known;
#[cfg(test)]
pub(crate) mod tests;

use known::Known;

const FIRST_PAUSE: Duration = Duration::from_millis(if cfg!(test) { 10 } else { 500 });
const LONGEST_PAUSE: Duration = Duration::from_secs(15);

/// An app hears of everything that comes in this time at once.
const BURST: Duration = Duration::from_millis(if cfg!(test) { 1 } else { 30 });

/// What is followed besides the projects and their tasks.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Follow {
    /// The daemon asks the agents about it only while somebody follows it.
    pub usage: bool,
}

/// To drop it closes its connections.
pub struct Machine {
    shared: Arc<Shared>,
}

impl Machine {
    /// Returns at once. `changed` is called from a thread of its own each time that
    /// [`Machine::snapshot`] has something new, and must not block for long.
    #[must_use]
    pub fn follow(
        id: MachineId,
        name: &str,
        way: Arc<dyn Open>,
        follow: Follow,
        changed: impl Fn() + Send + 'static,
    ) -> Self {
        let shared = Arc::new(Shared {
            way,
            follow,
            state: Mutex::new(State {
                known: Known::new(id, one_line(name)),
                is_closed: false,
                connects_again: false,
                ended: None,
                streams: Vec::new(),
            }),
            to_keep: Condvar::new(),
            to_tell: Condvar::new(),
        });
        let keeper = Arc::clone(&shared);
        thread::spawn(move || keeper.keep());
        let teller = Arc::clone(&shared);
        thread::spawn(move || teller.tell(&changed));
        Self { shared }
    }

    #[must_use]
    pub fn id(&self) -> MachineId {
        self.shared.state().known.id.clone()
    }

    #[must_use]
    pub fn snapshot(&self) -> Arc<Snapshot> {
        self.shared.state().known.snapshot()
    }

    pub fn rename(&self, name: &str) {
        self.shared.state().known.rename(one_line(name));
        self.shared.to_tell.notify_all();
    }

    /// Closes the connections and opens them at once, and starts a daemon that does not run if this
    /// can. For a person who does not want to wait, and for an app that comes back from the
    /// background, whose connections can be dead without a word. Nothing that is known gets lost.
    pub fn connect_again(&self) {
        let mut state = self.shared.state();
        state.connects_again = true;
        state.hang_up();
        drop(state);
        self.shared.to_keep.notify_all();
    }

    /// For one request. It never makes a daemon stop.
    pub(crate) fn connect(&self) -> Result<Connection, Failure> {
        Ok(self.connect_carried()?.0)
    }

    pub(crate) fn connect_carried(
        &self,
    ) -> Result<(Connection, Option<Arc<dyn Carrier>>), Failure> {
        let (id, name) = {
            let state = self.shared.state();
            (state.known.id.clone(), state.known.name.clone())
        };
        let way = &*self.shared.way;
        let (stream, carrier) = way.open_carried().map_err(|no_way| match no_way {
            NoWay::NotRunning => Failure::new(say!("the nook daemon does not run")),
            NoWay::Failed(why) | NoWay::Refused(why) => Failure::new(why),
        })?;
        match attempt_over(stream, START_TIMEOUT) {
            Ok(Attempt::Ready(connection)) => Ok((connection, carrier)),
            Ok(Attempt::OtherVersion {
                daemon_protocol, ..
            }) => Err(Failure::new(other_version(&id, &name, daemon_protocol))),
            Ok(Attempt::NotRunning | Attempt::Stopping) => {
                Err(Failure::new(say!("the nook daemon is stopping; try again")))
            }
            Err(error) => Err(Failure::from(error)),
        }
    }
}

impl Drop for Machine {
    fn drop(&mut self) {
        let mut state = self.shared.state();
        state.is_closed = true;
        state.hang_up();
        drop(state);
        self.shared.to_keep.notify_all();
        self.shared.to_tell.notify_all();
    }
}

fn other_version(id: &MachineId, name: &str, daemon: u32) -> String {
    let place = if *id == MachineId::this_computer() {
        say!("this computer").to_owned()
    } else {
        name.to_owned()
    };
    match older(daemon) {
        Older::App => say!(
            "nook on {place} is newer than this app. Update the app.",
            place
        ),
        Older::Nook => say!(
            "nook on {place} is older than this app. Run `nook self update` there.",
            place
        ),
    }
}

/// `daemon` is another version than that of the app.
fn older(daemon: u32) -> Older {
    if daemon > PROTOCOL_VERSION {
        Older::App
    } else {
        Older::Nook
    }
}

struct Shared {
    way: Arc<dyn Open>,
    follow: Follow,
    state: Mutex<State>,
    /// For the thread that keeps the connections.
    to_keep: Condvar,
    /// For the thread that tells the app.
    to_tell: Condvar,
}

struct State {
    known: Known,
    is_closed: bool,
    connects_again: bool,
    /// Why one of the connections ended, so that the others end too.
    ended: Option<String>,
    /// To end the connections from outside.
    streams: Vec<UnixStream>,
}

impl State {
    fn hang_up(&mut self) {
        for stream in self.streams.drain(..) {
            // It fails only if the other side was faster.
            let _ = stream.shutdown(Shutdown::Both);
        }
    }
}

impl Shared {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn tell(&self, changed: &dyn Fn()) {
        loop {
            let state = self.state();
            let waits = |state: &mut State| !state.known.is_new && !state.is_closed;
            let state = self.to_tell.wait_while(state, waits);
            let mut state = state.unwrap_or_else(PoisonError::into_inner);
            if state.is_closed {
                return;
            }
            state.known.is_new = false;
            drop(state);
            changed();
            thread::sleep(BURST);
        }
    }

    fn change(&self, change: impl FnOnce(&mut Known)) {
        change(&mut self.state().known);
        self.to_tell.notify_all();
    }

    fn keep(self: &Arc<Self>) {
        let mut pause = FIRST_PAUSE;
        let mut may_start = true;
        loop {
            let link = match self.open_all(may_start) {
                Ok(lines) => {
                    pause = FIRST_PAUSE;
                    Link::Offline {
                        why: self.serve(lines),
                    }
                }
                Err(link) => link,
            };
            let mut state = self.state();
            state.hang_up();
            // A person who asks for it sees no failure in between.
            if !state.connects_again {
                state.known.set_link(link);
                self.to_tell.notify_all();
            }
            let waits = |state: &mut State| !state.connects_again && !state.is_closed;
            let waited = self.to_keep.wait_timeout_while(state, pause, waits);
            let (mut state, _) = waited.unwrap_or_else(PoisonError::into_inner);
            if state.is_closed {
                return;
            }
            may_start = state.connects_again;
            state.connects_again = false;
            pause = if may_start {
                FIRST_PAUSE
            } else {
                (pause * 2).min(LONGEST_PAUSE)
            };
        }
    }

    fn open_all(&self, may_start: bool) -> Result<Lines, Link> {
        let projects = match self.open() {
            Err(Link::NotRunning) if may_start => {
                self.way.start().map_err(link_of)?;
                self.open()?
            }
            opened => opened?,
        };
        Ok(Lines {
            projects,
            news: self.open()?,
            usage: self.follow.usage.then(|| self.open()).transpose()?,
        })
    }

    fn open(&self) -> Result<Connection, Link> {
        let offline = |why: String| Link::Offline { why };
        let stream = self.way.open().map_err(link_of)?;
        let handle = stream.try_clone().map_err(|it| offline(it.to_string()))?;
        {
            let mut state = self.state();
            if state.is_closed {
                return Err(offline(say!("the app closed it").to_owned()));
            }
            state.streams.push(handle);
        }
        match attempt_over(stream, START_TIMEOUT) {
            Ok(Attempt::Ready(connection)) => Ok(connection),
            Ok(Attempt::NotRunning | Attempt::Stopping) => {
                Err(offline(say!("the daemon closed the connection").to_owned()))
            }
            Ok(Attempt::OtherVersion {
                daemon_protocol, ..
            }) => {
                let known = &self.state().known;
                Err(Link::OtherVersion {
                    older: older(daemon_protocol),
                    says: other_version(&known.id, &known.name, daemon_protocol),
                })
            }
            Err(error) => Err(offline(one_line(&format!("{error:#}")))),
        }
    }

    /// Returns why the connections ended.
    fn serve(self: &Arc<Self>, lines: Lines) -> String {
        self.state().ended = None;
        let started = lines.projects.watch_projects().and_then(|projects| {
            let (news, following) = lines.news.follow_projects()?;
            let usage = lines.usage.map(Connection::watch_usage).transpose()?;
            Ok((projects, news, usage, following))
        });
        let (mut projects, mut news, usage, following) = match started {
            Ok(started) => started,
            Err(error) => return one_line(&format!("{error:#}")),
        };
        self.change(|known| known.begin(following));
        thread::scope(|scope| {
            scope.spawn(|| self.read(|| projects.next(), Known::take_projects));
            scope.spawn(|| self.read(|| news.next(), Known::take_news));
            if let Some(mut usage) = usage {
                let take = |known: &mut Known, message| {
                    known.take_usage(message);
                    Ok(())
                };
                scope.spawn(move || self.read(|| usage.next(), take));
            }
            self.wait_for_the_end()
        })
    }

    fn read(
        &self,
        mut next: impl FnMut() -> std::io::Result<nook_protocol::protocol::Response>,
        take: impl Fn(&mut Known, nook_protocol::protocol::Response) -> Result<(), String>,
    ) {
        let why = loop {
            match next() {
                Ok(message) => {
                    let mut state = self.state();
                    if let Err(why) = take(&mut state.known, message) {
                        break why;
                    }
                    if state.known.is_new {
                        self.to_tell.notify_all();
                    }
                    if state.known.asks_at().is_some() {
                        self.to_keep.notify_all();
                    }
                }
                Err(error) if error.kind() == std::io::ErrorKind::UnexpectedEof => {
                    break say!("the connection ended").to_owned();
                }
                Err(error) => break one_line(&error.to_string()),
            }
        };
        self.state().ended.get_or_insert(why);
        self.to_keep.notify_all();
    }

    /// Meanwhile it asks again for the projects that the daemon refused.
    fn wait_for_the_end(&self) -> String {
        let mut state = self.state();
        loop {
            let asked_to_end = state.is_closed || state.connects_again;
            if asked_to_end || state.ended.is_some() {
                state.known.end();
                state.hang_up();
                return state.ended.take().unwrap_or_default();
            }
            let now = Instant::now();
            state.known.ask(now);
            let waited = match state.known.asks_at() {
                Some(at) => {
                    let pause = at.saturating_duration_since(now);
                    let waited = self.to_keep.wait_timeout(state, pause);
                    waited.unwrap_or_else(PoisonError::into_inner).0
                }
                None => { self.to_keep.wait(state) }.unwrap_or_else(PoisonError::into_inner),
            };
            state = waited;
        }
    }
}

fn link_of(no_way: NoWay) -> Link {
    match no_way {
        NoWay::NotRunning => Link::NotRunning,
        NoWay::Failed(why) => Link::Offline {
            why: one_line(&why),
        },
        NoWay::Refused(why) => Link::Refused {
            why: one_line(&why),
        },
    }
}

struct Lines {
    projects: Connection,
    news: Connection,
    usage: Option<Connection>,
}
