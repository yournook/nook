//! The threads that follow the daemon of a machine: one for its projects, one for the usage, and
//! one for which projects and groups there are.

use std::collections::BTreeMap;
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};
use std::{io, mem, thread};

use anyhow::{Error, bail};
use nook_client::{Address, Attempt, Connection, Following, START_TIMEOUT, unexpected};
use nook_protocol::project::ProjectName;
use nook_protocol::protocol::Response;

use crate::Message;
use crate::app::Update;
use crate::machine::{Machine, MachineId};
use crate::space::Spaces;
use crate::waits::{Rest, Waits};

/// How long to wait before the daemon is tried again. No test looks at how long that is.
const RETRY: Duration = Duration::from_millis(if cfg!(test) { 10 } else { 500 });

/// How many threads at most do a handshake with another machine at the same time. Each can be a
/// login of its own, and OpenSSH begins to refuse some while 10 are not through, if its
/// `MaxStartups` is not set. That leaves two for other commands.
const AT_ONCE: usize = 8;

/// The way to the daemon of each machine. What happens to one says nothing about the others.
pub(crate) type Accesses = BTreeMap<MachineId, Access>;

/// The only way from the UI to the daemon of a machine, which all threads share. It never starts a
/// daemon.
///
/// A handshake with an idle daemon of an older version stops it, so once one thread has seen
/// another version, no other tries. No thread has to think of that: `clippy.toml` refuses
/// every other way to connect in this crate.
#[derive(Debug, Clone)]
pub(crate) struct Access {
    /// Whose daemon it is.
    pub(crate) id: MachineId,
    daemon: Address,
    /// The same for what is said about it.
    machine: Machine,
    /// The requests of all threads that have no answer yet.
    pub(crate) waits: Waits,
    /// Only for a daemon on another machine. It holds back what the user asks for too, which
    /// gets the last failure at once.
    rest: Option<Arc<Mutex<Rest>>>,
    /// How long a thread waits for a daemon that says nothing, during the handshakes of others
    /// and its own. It begins again when the daemon answers another thread.
    patience: Duration,
    handshakes: Arc<Mutex<Handshakes>>,
}

/// The handshakes of all threads.
#[derive(Debug, Default)]
struct Handshakes {
    next: Next,
    /// How many threads do one now.
    running: usize,
    /// These wait for what one of them finds. They hear nothing if that says nothing about their
    /// own, and look again.
    waiting: Vec<Sender<Heard>>,
}

/// Who may begin a handshake.
#[derive(Debug, Default, PartialEq, Eq)]
enum Next {
    /// One thread, for all.
    #[default]
    One,
    /// Nobody, until the one that does it for all is done. So none begins after one that found a
    /// daemon of another version.
    Nobody,
    /// Up to [`AT_ONCE`] threads. Only for another machine, where a handshake never stops a
    /// daemon, and only once it has answered: after a loss there is one login and not many.
    Several,
    /// Nobody anymore, because the daemon belongs to another version of nook.
    NoMore,
}

/// What a thread that waits hears of the handshake of another one.
#[derive(Debug)]
enum Heard {
    /// The daemon answered, so this one looks again, with all of its time.
    Answered,
    /// The daemon is not there, or goes away.
    Nothing,
    /// It failed, and that is the failure of this one too.
    Failed(String),
}

impl Access {
    pub(crate) fn new(id: MachineId, daemon: impl Into<Address>) -> Self {
        let daemon = daemon.into();
        let is_far = matches!(daemon, Address::Ssh(_));
        let handshakes = Handshakes {
            // The UI opens with a connection, so the daemon has answered.
            next: if is_far { Next::Several } else { Next::One },
            ..Handshakes::default()
        };
        Self {
            id,
            waits: Waits::default(),
            rest: is_far.then(Arc::default),
            machine: (&daemon).into(),
            daemon,
            patience: START_TIMEOUT,
            handshakes: Arc::new(Mutex::new(handshakes)),
        }
    }

    /// Connects for something that the user asked for.
    pub(crate) fn connect(&self) -> anyhow::Result<Connection> {
        match self.attempt()? {
            Tried::Ready(connection) => Ok(connection),
            Tried::Nothing => bail!(self.machine.no_daemon()),
            Tried::OtherVersion => bail!(self.machine.other_version()),
        }
    }

    /// Makes one try at the daemon, or shares the failure of the one that another thread
    /// makes now.
    fn attempt(&self) -> anyhow::Result<Tried> {
        // Since when this thread waits for a daemon that says nothing. That uses up its
        // patience.
        let mut silent_since = None::<Instant>;
        let mut may_try_again = true;
        loop {
            let left = silent_since.map_or(self.patience, |since| {
                self.patience.saturating_sub(since.elapsed())
            });
            if left.is_zero() {
                bail!(self.machine.no_answer());
            }
            let mut handshakes = self.handshakes();
            if handshakes.next == Next::NoMore {
                return Ok(Tried::OtherVersion);
            }
            if handshakes.next != Next::Nobody && handshakes.running < AT_ONCE {
                if let Some(failure) = self.rest().and_then(|it| it.failure(Instant::now())) {
                    return failure.map(|()| Tried::Nothing).map_err(Error::msg);
                }
                let for_all = handshakes.next == Next::One;
                if for_all {
                    handshakes.next = Next::Nobody;
                }
                handshakes.running += 1;
                drop(handshakes);
                let tried = self.shake_hands(left, for_all);
                let is_known = match &tried {
                    Ok(tried) => !matches!(tried, Tried::Nothing),
                    Err(error) => is_timeout(error),
                };
                if for_all || is_known || !mem::take(&mut may_try_again) {
                    return tried;
                }
                // Maybe the connection was lost. The next try finds that out for all.
                continue;
            }
            let (sender, found) = channel();
            handshakes.waiting.push(sender);
            drop(handshakes);
            silent_since.get_or_insert_with(Instant::now);
            match found.recv_timeout(left) {
                Ok(Heard::Answered) => silent_since = None,
                Ok(Heard::Nothing) => return Ok(Tried::Nothing),
                Ok(Heard::Failed(why)) => return Err(Error::msg(why)),
                Err(_) => {}
            }
        }
    }

    /// Does a handshake that this thread has counted as running. What it finds holds `for_all`, or
    /// a failure is only its own and makes the next one for all. If the daemon does not answer
    /// within `limit`, that says something to those that wait only if this thread had not lost a
    /// part of its time before.
    fn shake_hands(&self, limit: Duration, for_all: bool) -> anyhow::Result<Tried> {
        #[expect(clippy::disallowed_methods, reason = "this is the only way")]
        let attempt = nook_client::attempt_within(&self.daemon, limit);
        let tried = attempt.map(|attempt| match attempt {
            Attempt::Ready(ready) => Tried::Ready(ready),
            Attempt::NotRunning | Attempt::Stopping => Tried::Nothing,
            Attempt::OtherVersion { .. } => Tried::OtherVersion,
        });
        if for_all && let Some(mut rest) = self.rest() {
            let failure = match &tried {
                Ok(Tried::Ready(_) | Tried::OtherVersion) => None,
                Ok(Tried::Nothing) => Some(Ok(())),
                Err(error) => Some(Err(format!("{error:#}"))),
            };
            rest.after(failure, Instant::now());
        }
        let is_late = tried.as_ref().is_err_and(is_timeout);
        // All places were taken by handshakes without an answer if somebody still waits then.
        let is_shared = if is_late {
            limit >= self.patience
        } else {
            for_all
        };
        let mut handshakes = self.handshakes();
        handshakes.running -= 1;
        handshakes.next = match (&tried, &handshakes.next) {
            (Ok(Tried::OtherVersion), _) | (_, Next::NoMore) => Next::NoMore,
            // Another thread does one for all.
            (_, Next::Nobody) if !for_all => Next::Nobody,
            (Ok(Tried::Ready(_)), _) if for_all && self.rest.is_some() => Next::Several,
            (Ok(Tried::Ready(_)), Next::Several) => Next::Several,
            _ => Next::One,
        };
        let waiting = mem::take(&mut handshakes.waiting);
        drop(handshakes);
        for thread in waiting {
            // A thread that has waited long enough is gone.
            let _ = match &tried {
                Ok(Tried::Ready(_) | Tried::OtherVersion) => thread.send(Heard::Answered),
                _ if !is_shared => Ok(()),
                Ok(Tried::Nothing) => thread.send(Heard::Nothing),
                Err(error) => thread.send(Heard::Failed(format!("{error:#}"))),
            };
        }
        tried
    }

    /// Takes in that a connection was lost. The daemon may be gone, so one thread looks for all.
    fn lost(&self) {
        let mut handshakes = self.handshakes();
        if handshakes.next == Next::Several {
            handshakes.next = Next::One;
        }
    }

    fn handshakes(&self) -> MutexGuard<'_, Handshakes> {
        { self.handshakes.lock() }.unwrap_or_else(PoisonError::into_inner)
    }

    fn rest(&self) -> Option<MutexGuard<'_, Rest>> {
        let rest = self.rest.as_ref()?;
        Some(rest.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

/// Whether a handshake failed with `error` because the daemon did not answer in time.
fn is_timeout(error: &Error) -> bool {
    // It depends on the system which of the two it is.
    let is_late = |kind| matches!(kind, io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut);
    { error.downcast_ref::<io::Error>() }.is_some_and(|error| is_late(error.kind()))
}

/// What one try at the daemon found.
#[derive(Debug)]
enum Tried {
    Ready(Connection),
    /// The daemon is not there, or goes away.
    Nothing,
    OtherVersion,
}

/// Follows the projects of a machine, all over one connection. The loop says which they are, and
/// the thread that does [`Follower::run`] passes on what the daemon tells of them.
#[derive(Debug, Clone)]
pub(crate) struct Follower {
    access: Access,
    followed: Arc<Mutex<Followed>>,
}

#[derive(Debug, Default)]
struct Followed {
    projects: BTreeMap<ProjectName, Progress>,
    /// What tells the daemon which projects these are, while there is a connection.
    connection: Option<Following>,
}

/// How far a project is followed.
#[derive(Debug)]
struct Progress {
    /// The number of its space.
    space: u64,
    /// The last event that came, or `None` before the snapshot.
    after: Option<u64>,
    /// When to ask the daemon to follow it, or `None` once it was asked.
    ask_at: Option<Instant>,
}

impl Follower {
    pub(crate) fn new(access: Access) -> Self {
        Self {
            access,
            followed: Arc::default(),
        }
    }

    /// Follows the projects that `spaces` has of this machine, and no others. Nothing changes for
    /// those that stay, except that the daemon is asked again for one that it refused a while ago.
    /// The loop does this in each round, so that no way of adding or removing a space can forget it.
    pub(crate) fn fit(&self, spaces: &Spaces) {
        let spaces = spaces.iter();
        let here = spaces.filter(|space| space.project.machine == self.access.id);
        let mut wanted: BTreeMap<_, _> = here
            .map(|space| (&space.project.name, space.number))
            .collect();
        let mut followed = self.followed();
        let Followed {
            projects,
            connection,
        } = &mut *followed;
        projects.retain(|name, progress| {
            // A project that was removed and added again has a new space, which begins anew.
            let stays = wanted.get(name) == Some(&progress.space);
            if stays {
                wanted.remove(name);
            } else if let Some(connection) = connection {
                let _ = connection.unsubscribe(name.clone());
            }
            stays
        });
        projects.extend(wanted.into_iter().map(|(name, space)| {
            let progress = Progress {
                space,
                after: None,
                ask_at: Some(Instant::now()),
            };
            (name.clone(), progress)
        }));
        followed.ask();
    }

    /// Passes on what the daemon tells, first over `connection`. After a loss it tries the daemon
    /// again, never starting one, and each project goes on after the last event that came.
    ///
    /// Ends for good when the UI is gone, or when the daemon belongs to another version of nook,
    /// because the screen says what to do.
    pub(crate) fn run(&self, connection: Connection, updates: &Sender<Message>) {
        let mut tried = Ok(Tried::Ready(connection));
        loop {
            let lost = match tried {
                Ok(Tried::Ready(connection)) => {
                    let Some(why) = self.read(connection, updates) else {
                        return;
                    };
                    self.access.lost();
                    Some(why)
                }
                Ok(Tried::Nothing) => self.access.machine.nothing_there(),
                Ok(Tried::OtherVersion) => {
                    self.tell_all(updates, || Update::OtherVersion);
                    return;
                }
                Err(error) => Some(format!("{error:#}")),
            };
            if let Some(why) = lost
                && !self.tell_all(updates, || Update::Lost(why.clone()))
            {
                return;
            }
            thread::sleep(RETRY);
            tried = self.access.attempt();
        }
    }

    /// Passes on what comes over `connection` until it ends. Returns why it did, or `None` if the
    /// UI is gone.
    fn read(&self, connection: Connection, updates: &Sender<Message>) -> Option<String> {
        let (mut messages, following) = match connection.follow_projects() {
            Ok(both) => both,
            Err(error) => return Some(format!("{error:#}")),
        };
        self.followed().begin(following);
        let why = loop {
            match messages.next() {
                Ok(Response::Followed { project, news }) => {
                    let space = self.followed().take_in(&project, &news);
                    if let Some(space) = space {
                        let update = Message::Daemon(space, Update::Message(*news));
                        updates.send(update).ok()?;
                    }
                }
                Ok(other) => break unexpected(other).to_string(),
                Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => {
                    break self.access.machine.ended().to_owned();
                }
                Err(error) => break error.to_string(),
            }
        };
        self.followed().connection = None;
        Some(why)
    }

    /// Tells the space of every project. Returns whether the UI is there.
    fn tell_all(&self, updates: &Sender<Message>, update: impl Fn() -> Update) -> bool {
        let followed = self.followed();
        let mut spaces = followed.projects.values().map(|progress| progress.space);
        spaces.all(|space| updates.send(Message::Daemon(space, update())).is_ok())
    }

    fn followed(&self) -> MutexGuard<'_, Followed> {
        { self.followed.lock() }.unwrap_or_else(PoisonError::into_inner)
    }
}

impl Followed {
    /// Asks for every project over the new `connection`.
    fn begin(&mut self, connection: Following) {
        self.connection = Some(connection);
        for progress in self.projects.values_mut() {
            progress.ask_at = Some(Instant::now());
        }
        self.ask();
    }

    /// Asks the daemon for each project whose time has come.
    fn ask(&mut self) {
        let Some(connection) = &mut self.connection else {
            return;
        };
        for (name, progress) in &mut self.projects {
            if progress
                .ask_at
                .take_if(|at| *at <= Instant::now())
                .is_some()
            {
                // If the connection has ended, the thread that reads it finds that out.
                let _ = connection.subscribe(name.clone(), progress.after);
            }
        }
    }

    /// Notes how far `project` is with these `news`. Returns the number of the space that they
    /// are for, or `None` if that is gone.
    fn take_in(&mut self, project: &ProjectName, news: &Response) -> Option<u64> {
        let progress = self.projects.get_mut(project)?;
        match news {
            Response::Snapshot(snapshot) => progress.after = Some(snapshot.seq),
            Response::Error { .. } => {
                // It can be that the daemon does not know the last event.
                progress.after = None;
                progress.ask_at = Some(Instant::now() + RETRY);
            }
            // Its snapshot has not come, so this is for the space that it had before.
            _ if progress.after.is_none() => return None,
            Response::Event(recorded) => progress.after = Some(recorded.seq),
            _ => {}
        }
        Some(progress.space)
    }
}

/// Passes on the usage of the agents, for as long as the UI is there. Like [`Follower::run`],
/// it never starts a daemon, and it ends for good if that is of another version.
pub(crate) fn watch_usage(access: &Access, updates: &Sender<Message>) {
    loop {
        // What goes wrong is told by the thread that follows the projects.
        match access.attempt() {
            Ok(Tried::Ready(connection)) => {
                if let Ok(mut messages) = connection.watch_usage() {
                    while let Ok(Response::Usage { usages, accounts }) = messages.next() {
                        let known = Some((usages, accounts));
                        if updates.send(Message::Usage(access.id, known)).is_err() {
                            return;
                        }
                    }
                }
                if updates.send(Message::Usage(access.id, None)).is_err() {
                    return;
                }
            }
            Ok(Tried::OtherVersion) => return,
            Ok(Tried::Nothing) | Err(_) => {}
        }
        thread::sleep(RETRY);
    }
}

/// Passes on the projects and the groups when any client changes them, like [`watch_usage`].
/// After a lost connection the whole list comes again.
pub(crate) fn watch_projects(access: &Access, updates: &Sender<Message>) {
    loop {
        match access.attempt() {
            Ok(Tried::Ready(connection)) => {
                if let Ok(mut messages) = connection.watch_projects() {
                    while let Ok(Response::Projects(list)) = messages.next() {
                        if updates.send(Message::Projects(access.id, list)).is_err() {
                            return;
                        }
                    }
                }
            }
            Ok(Tried::OtherVersion) => return,
            Ok(Tried::Nothing) | Err(_) => {}
        }
        thread::sleep(RETRY);
    }
}

#[cfg(test)]
mod tests;
