//! The threads that follow the daemon of a machine: one for each project, one for the usage, and
//! one for which projects and groups there are.

use std::collections::BTreeMap;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};
use std::{io, mem, thread};

use anyhow::{Error, bail};
use nook_client::{Address, Attempt, Connection, START_TIMEOUT};
use nook_protocol::project::ProjectName;
use nook_protocol::protocol::{ErrorCode, ListedProject, Response};

use crate::Message;
use crate::app::Update;
use crate::machine::{Machine, MachineId, ProjectKey};
use crate::space::ToFollow;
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

/// Follows the project of `space` on `first`, or on a connection of its own that it
/// makes at once if there is no first. After a loss it tries the daemon again,
/// never starting one, and follows from a snapshot, which is all that the board
/// needs.
///
/// Ends for good when the UI is gone, when the daemon belongs to another version
/// of nook, because the screen says what to do, when the project is not registered
/// anymore, or when its space is gone. The last is checked after every message,
/// after a loss, and before each try, so that a thread that is blocked in a read
/// ends with the next message. The thread that runs it does not report that as a
/// failure.
pub(crate) fn follow(
    access: &Access,
    space: &ToFollow,
    first: Option<Connection>,
    updates: &Sender<Message>,
) {
    let ToFollow {
        number,
        project: ProjectKey { name: project, .. },
        gone,
    } = space;
    let is_gone = || gone.load(Ordering::Acquire);
    let tell = |update| !is_gone() && updates.send(Message::Daemon(*number, update)).is_ok();
    let mut waits = first.is_some();
    let mut connection = first;
    let mut told = None::<String>;
    loop {
        if is_gone() {
            return;
        }
        if let Some(connection) = connection.take() {
            let Some(end) = read(connection, access.machine.ended(), project, &tell) else {
                return;
            };
            told = None;
            let is_lost = matches!(end, Update::Lost(_));
            if is_lost {
                access.lost();
            }
            if !tell(end) {
                return;
            }
            if is_removed(access, project) {
                if is_lost {
                    // Nothing tries again, so it must not go on saying so.
                    let why = "the project was removed";
                    let refusal = Response::error(ErrorCode::RequestFailed, why);
                    tell(Update::Message(refusal));
                }
                return;
            }
        }
        if std::mem::replace(&mut waits, true) {
            thread::sleep(RETRY);
        }
        if is_gone() {
            return;
        }
        let failure = match access.attempt() {
            Ok(Tried::Ready(ready)) => {
                connection = Some(ready);
                None
            }
            Ok(Tried::Nothing) => access.machine.nothing_there(),
            Ok(Tried::OtherVersion) => {
                tell(Update::OtherVersion);
                return;
            }
            Err(error) => Some(format!("{error:#}")),
        };
        if let Some(reason) = failure
            && told.as_ref() != Some(&reason)
        {
            told = Some(reason.clone());
            if !tell(Update::Lost(reason)) {
                return;
            }
        }
    }
}

/// Passes on the usage of the agents, for as long as the UI is there. Like [`follow`],
/// it never starts a daemon, and it ends for good if that is of another version.
pub(crate) fn watch_usage(access: &Access, updates: &Sender<Message>) {
    loop {
        // What goes wrong is told by the threads that follow the projects.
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

/// Whether the daemon says that there is no project with this name. It refuses to
/// follow such a project. That it does not say which projects there are is not an
/// answer.
fn is_removed(access: &Access, project: &ProjectName) -> bool {
    let Ok(mut daemon) = access.connect() else {
        return false;
    };
    let is_other = |listed: &ListedProject| listed.project.name != *project;
    daemon
        .projects(None)
        .is_ok_and(|list| list.projects.iter().all(is_other))
}

/// Passes on the messages of a subscription until its end. Returns that end, which is the
/// refusal of the daemon or else a loss, or `None` if the UI is gone. The reason of a loss is
/// `ended` if nobody says why.
fn read(
    connection: Connection,
    ended: &str,
    project: &ProjectName,
    tell: &impl Fn(Update) -> bool,
) -> Option<Update> {
    let mut subscription = match connection.subscribe(project.clone()) {
        Ok(subscription) => subscription,
        Err(error) => return Some(Update::Lost(format!("{error:#}"))),
    };
    loop {
        match subscription.next() {
            Ok(refusal @ Response::Error { .. }) => return Some(Update::Message(refusal)),
            Ok(message) => {
                if !tell(Update::Message(message)) {
                    return None;
                }
            }
            Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => {
                return Some(Update::Lost(ended.to_owned()));
            }
            Err(error) => return Some(Update::Lost(error.to_string())),
        }
    }
}

#[cfg(test)]
mod tests;
