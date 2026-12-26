//! The threads that follow the daemon: one for each project, one for the usage, and one for
//! which projects and groups there are.

use std::sync::atomic::Ordering;
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};
use std::{io, mem, thread};

use anyhow::{Error, bail};
use nook_client::{Address, Attempt, Connection, START_TIMEOUT};
use nook_core::project::ProjectName;
use nook_core::protocol::{ErrorCode, ListedProject, Response};

use crate::Message;
use crate::app::Update;
use crate::machine::Machine;
use crate::space::ToFollow;
use crate::waits::{Rest, Waits};

/// How long to wait before the daemon is tried again.
const RETRY: Duration = Duration::from_millis(500);

/// The only way from the UI to the daemon, which all threads share. It never starts a daemon.
///
/// A handshake with an idle daemon of an older version stops it, so once one thread has seen
/// another version, no other tries. No thread has to think of that: `clippy.toml` refuses
/// every other way to connect in this crate.
#[derive(Debug, Clone)]
pub(crate) struct Access {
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

/// Only one thread at a time does a handshake, so that none begins after one that found a
/// daemon of another version.
#[derive(Debug, Default)]
enum Handshakes {
    #[default]
    None,
    /// A thread does one, and these wait for what it finds. They hear nothing after the
    /// timeout of a thread that had only a part of its time left, and look again.
    One(Vec<Sender<Heard>>),
    /// The daemon belongs to another version of nook.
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
    pub(crate) fn new(daemon: impl Into<Address>) -> Self {
        let daemon = daemon.into();
        Self {
            waits: Waits::default(),
            rest: matches!(daemon, Address::Ssh(_)).then(Arc::default),
            machine: (&daemon).into(),
            daemon,
            patience: START_TIMEOUT,
            handshakes: Arc::default(),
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
        loop {
            let left = silent_since.map_or(self.patience, |since| {
                self.patience.saturating_sub(since.elapsed())
            });
            if left.is_zero() {
                bail!(self.machine.no_answer());
            }
            let mut handshakes = self.handshakes();
            let found = match &mut *handshakes {
                Handshakes::NoMore => return Ok(Tried::OtherVersion),
                Handshakes::One(waiting) => {
                    let (sender, found) = channel();
                    waiting.push(sender);
                    found
                }
                Handshakes::None => {
                    if let Some(failure) = self.rest().and_then(|it| it.failure(Instant::now())) {
                        return failure.map(|()| Tried::Nothing).map_err(Error::msg);
                    }
                    *handshakes = Handshakes::One(Vec::new());
                    drop(handshakes);
                    return self.shake_hands(left);
                }
            };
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

    /// Does the handshake for which this thread has made the others wait. If the daemon does
    /// not answer within `limit`, that says something to them only if this thread had not
    /// lost a part of its time before.
    fn shake_hands(&self, limit: Duration) -> anyhow::Result<Tried> {
        #[expect(clippy::disallowed_methods, reason = "this is the only way")]
        let attempt = nook_client::attempt_within(&self.daemon, limit);
        let tried = attempt.map(|attempt| match attempt {
            Attempt::Ready(ready) => Tried::Ready(ready),
            Attempt::NotRunning | Attempt::Stopping => Tried::Nothing,
            Attempt::OtherVersion { .. } => Tried::OtherVersion,
        });
        let next = match tried {
            Ok(Tried::OtherVersion) => Handshakes::NoMore,
            _ => Handshakes::None,
        };
        if let Some(mut rest) = self.rest() {
            let failure = match &tried {
                Ok(Tried::Ready(_) | Tried::OtherVersion) => None,
                Ok(Tried::Nothing) => Some(Ok(())),
                Err(error) => Some(Err(format!("{error:#}"))),
            };
            rest.after(failure, Instant::now());
        }
        let gave_up_early = limit < self.patience && tried.as_ref().is_err_and(is_timeout);
        let before = mem::replace(&mut *self.handshakes(), next);
        if let Handshakes::One(waiting) = before {
            for thread in waiting {
                // A thread that has waited long enough is gone.
                let _ = match &tried {
                    Ok(Tried::Ready(_) | Tried::OtherVersion) => thread.send(Heard::Answered),
                    Ok(Tried::Nothing) => thread.send(Heard::Nothing),
                    Err(_) if gave_up_early => Ok(()),
                    Err(error) => thread.send(Heard::Failed(format!("{error:#}"))),
                };
            }
        }
        tried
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
        project,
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
                        if updates.send(Message::Usage(known)).is_err() {
                            return;
                        }
                    }
                }
                if updates.send(Message::Usage(None)).is_err() {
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
                        if updates.send(Message::Projects(list)).is_err() {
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
mod tests {
    use std::io::{BufRead as _, BufReader, ErrorKind, Write as _};
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::mpsc::{self, Receiver, RecvTimeoutError, TryRecvError};
    use std::thread;
    use std::time::{Duration, Instant};

    use nook_core::paths::NookDir;
    use nook_core::protocol::{ErrorCode, ListedProject, Place, ProjectList, Request, Response};
    use nook_test_support::TempHome;

    use super::{Access, Handshakes, Heard, follow, is_removed};
    use crate::Message;
    use crate::app::Update;
    use crate::fixtures::{FakeDaemon, greet, machine, name, of_another_version, project, welcome};
    use crate::machine::Machine;
    use crate::space::ToFollow;
    use crate::waits::Rest;

    /// Long enough for every machine. A test that passes does not wait for it.
    const LONG: Duration = Duration::from_secs(60);

    /// What came of a try to connect.
    type Came = Receiver<Result<(), String>>;

    /// A daemon that does nothing by itself, and a way to it for threads that have patience.
    fn silent_daemon() -> (TempHome, UnixListener, Access) {
        let home = TempHome::new();
        std::fs::create_dir_all(home.nook_dir()).unwrap();
        let nook = NookDir::new(home.nook_dir());
        let listener = UnixListener::bind(nook.socket()).unwrap();
        let mut access = Access::new(nook);
        access.patience = LONG;
        (home, listener, access)
    }

    /// Connects in a thread of its own.
    fn connect(access: &Access) -> Came {
        let (sender, came) = mpsc::channel();
        let access = access.clone();
        thread::spawn(move || {
            let connected = access.connect().map(drop);
            sender.send(connected.map_err(|error| format!("{error:#}")))
        });
        came
    }

    /// Takes the handshake of a first thread, and gives it once `others` more wait for it.
    fn hold_up(listener: &UnixListener, access: &Access, others: usize) -> (UnixStream, Vec<Came>) {
        let mut came = vec![connect(access)];
        let (stream, _) = listener.accept().unwrap();
        came.extend((0..others).map(|_| connect(access)));
        let waiting = || match &*access.handshakes() {
            Handshakes::One(waiting) => waiting.len(),
            other => panic!("nobody does a handshake: {other:?}"),
        };
        while waiting() < others {
            thread::yield_now();
        }
        (stream, came)
    }

    /// Connects in a thread that waits for a handshake, which the test does then.
    fn wait_for_the_test(access: &Access) -> Came {
        *access.handshakes() = Handshakes::One(Vec::new());
        let came = connect(access);
        while !matches!(&*access.handshakes(), Handshakes::One(waiting) if !waiting.is_empty()) {
            thread::yield_now();
        }
        came
    }

    /// The next connection, which the thread of `came` makes before it is done.
    fn accept_from(listener: &UnixListener, came: &Came) -> UnixStream {
        listener.set_nonblocking(true).unwrap();
        loop {
            if let Ok((stream, _)) = listener.accept() {
                stream.set_nonblocking(false).unwrap();
                return stream;
            }
            match came.try_recv() {
                Err(TryRecvError::Empty) => thread::yield_now(),
                done => panic!("it did not connect: {done:?}"),
            }
        }
    }

    fn assert_nobody_else_connected(listener: &UnixListener) {
        listener.set_nonblocking(true).unwrap();
        let other = listener.accept().unwrap_err();
        assert_eq!(other.kind(), ErrorKind::WouldBlock);
    }

    #[test]
    fn threads_that_come_during_a_handshake_that_fails_share_the_failure() {
        for (answer, why) in [
            (None, "the daemon does not run"),
            (
                Some(Response::Pong),
                "the daemon answered the handshake with Pong",
            ),
        ] {
            let (_home, listener, access) = silent_daemon();
            let (stream, came) = hold_up(&listener, &access, 3);

            match answer {
                Some(answer) => greet(stream, &answer),
                None => drop(stream),
            }

            for came in came {
                assert_eq!(came.recv_timeout(LONG).unwrap(), Err(why.to_owned()));
            }
            assert_nobody_else_connected(&listener);
        }
    }

    #[test]
    fn threads_that_come_during_a_handshake_with_another_version_make_none() {
        let (_home, listener, access) = silent_daemon();
        let (stream, came) = hold_up(&listener, &access, 3);

        greet(stream, &of_another_version());

        for came in came {
            let error = came.recv_timeout(LONG).unwrap().unwrap_err();
            assert_eq!(error, Machine::default().other_version());
        }
        assert_nobody_else_connected(&listener);
    }

    #[test]
    fn threads_that_come_during_a_handshake_that_succeeds_make_their_own() {
        let (_home, listener, access) = silent_daemon();
        let (stream, came) = hold_up(&listener, &access, 2);

        greet(stream, &welcome());
        for _ in 0..2 {
            let (stream, _) = listener.accept().unwrap();
            greet(stream, &welcome());
        }

        for came in came {
            assert_eq!(came.recv_timeout(LONG).unwrap(), Ok(()));
        }
        assert_nobody_else_connected(&listener);
    }

    #[test]
    fn another_machine_gets_a_rest_after_a_failure_and_none_after_a_success() {
        let (_home, listener, local) = silent_daemon();
        let access = Access {
            rest: Some(Arc::default()),
            ..local
        };
        let failed = connect(&access);
        greet(listener.accept().unwrap().0, &Response::Pong);
        let why = failed.recv_timeout(LONG).unwrap().unwrap_err();
        // It does not depend on how long this test takes.
        let far = Instant::now() + LONG;
        access.rest().unwrap().after(Some(Err(why.clone())), far);

        assert_eq!(access.connect().unwrap_err().to_string(), why);
        assert_nobody_else_connected(&listener);

        listener.set_nonblocking(false).unwrap();
        *access.rest().unwrap() = Rest::default();
        for _ in 0..2 {
            let came = connect(&access);
            greet(listener.accept().unwrap().0, &welcome());
            assert_eq!(came.recv_timeout(LONG).unwrap(), Ok(()));
        }
        let came = connect(&access);
        drop(listener.accept().unwrap());
        let gone = "the daemon does not run";
        assert_eq!(came.recv_timeout(LONG).unwrap(), Err(gone.to_owned()));
        assert!(access.rest().unwrap().failure(Instant::now()).is_some());
    }

    #[test]
    fn a_thread_waits_for_the_handshake_of_another_one_only_so_long() {
        let (_home, listener, access) = silent_daemon();
        let (stream, came) = hold_up(&listener, &access, 0);

        let hasty = Access {
            patience: Duration::from_millis(1),
            ..access
        };
        let error = hasty.connect().unwrap_err();

        assert_eq!(error.to_string(), "the daemon does not answer");
        assert!(came[0].try_recv().is_err(), "the first one still waits");
        // The daemon answers after all.
        greet(stream, &welcome());
        assert_eq!(came[0].recv_timeout(LONG).unwrap(), Ok(()));
        assert_nobody_else_connected(&listener);
    }

    #[test]
    fn a_thread_tries_by_itself_after_the_timeout_of_one_that_had_less_time_left() {
        let (_home, listener, access) = silent_daemon();
        let came = wait_for_the_test(&access);

        access.shake_hands(Duration::from_millis(1)).unwrap_err();

        let _too_late = listener.accept().unwrap();
        let stream = accept_from(&listener, &came);
        greet(stream, &welcome());
        assert_eq!(came.recv_timeout(LONG).unwrap(), Ok(()));
        assert_nobody_else_connected(&listener);
    }

    #[test]
    fn a_thread_shares_an_answer_that_came_to_one_that_had_less_time_left() {
        let (_home, listener, access) = silent_daemon();
        let came = wait_for_the_test(&access);

        let of_daemon = listener.try_clone().unwrap();
        let daemon = thread::spawn(move || {
            let (stream, _) = of_daemon.accept().unwrap();
            greet(stream, &Response::Pong);
        });
        access.shake_hands(LONG / 2).unwrap_err();

        let why = "the daemon answered the handshake with Pong";
        assert_eq!(came.recv_timeout(LONG).unwrap(), Err(why.to_owned()));
        daemon.join().unwrap();
        assert_nobody_else_connected(&listener);
    }

    #[test]
    fn a_thread_shares_the_timeout_of_one_that_had_all_its_time() {
        let (_home, _listener, access) = silent_daemon();
        let brief = Access {
            patience: Duration::from_millis(50),
            ..access.clone()
        };
        // On a slow machine the handshake can be over before this one waits for it. Then it
        // waits for that of another thread.
        let found = 'waits: loop {
            let first = connect(&brief);
            while let Err(TryRecvError::Empty) = first.try_recv() {
                if let Handshakes::One(waiting) = &mut *access.handshakes() {
                    let (sender, found) = mpsc::channel();
                    waiting.push(sender);
                    break 'waits found;
                }
            }
        };

        let why = "the handshake with the daemon failed";
        match found.recv_timeout(LONG).unwrap() {
            Heard::Failed(shared) => assert!(shared.starts_with(why), "{shared}"),
            other => panic!("the daemon did not answer: {other:?}"),
        }
    }

    /// Whether a thread that waited for the handshake that `other` does has all its time for
    /// its own one then. Only a timeout after all of it is shared with those that wait.
    fn has_all_its_time_after(other: impl Fn(&Access, &UnixListener)) -> bool {
        // On a slow machine the thread can be done before another one waits for it. Then it
        // is tried again.
        let (found, _daemon) = 'waits: loop {
            let (home, listener, access) = silent_daemon();
            let brief = Access {
                patience: Duration::from_millis(200),
                ..access.clone()
            };
            let came = wait_for_the_test(&brief);
            other(&access, &listener);
            while let Err(TryRecvError::Empty) = came.try_recv() {
                if let Handshakes::One(waiting) = &mut *access.handshakes() {
                    let (sender, found) = mpsc::channel();
                    waiting.push(sender);
                    break 'waits (found, (home, listener));
                }
            }
        };
        match found.recv_timeout(LONG) {
            Ok(Heard::Failed(_)) => true,
            Err(RecvTimeoutError::Disconnected) => false,
            other => panic!("the handshake did not time out: {other:?}"),
        }
    }

    #[test]
    fn only_a_daemon_that_says_nothing_uses_up_the_patience_of_a_thread() {
        let answered = has_all_its_time_after(|access, listener| {
            thread::scope(|scope| {
                scope.spawn(|| greet(listener.accept().unwrap().0, &welcome()));
                access.shake_hands(LONG).unwrap();
            });
        });
        assert!(answered, "the daemon answered the other thread");

        let silent = has_all_its_time_after(|access, _| {
            access.shake_hands(Duration::from_millis(1)).unwrap_err();
        });
        assert!(!silent, "the daemon said nothing to the other thread");
    }

    /// What a daemon that has the projects `names` answers to a request for them.
    fn list(names: &[&str]) -> Response {
        let listed = names.iter().map(|&name| ListedProject {
            project: project(name),
            label: name.to_owned(),
        });
        Response::Projects(ProjectList {
            projects: listed.collect(),
            groups: Vec::new(),
            place: Place::Elsewhere,
            home: None,
        })
    }

    #[test]
    fn the_projects_are_passed_on_again_after_a_lost_connection_until_nobody_listens() {
        let (_home, listener, access) = silent_daemon();
        let (told, updates) = mpsc::channel();
        // Each connection gets one list, and is closed.
        let give = move |names: &[&str]| {
            let (mut stream, _) = listener.accept().unwrap();
            let mut lines = BufReader::new(stream.try_clone().unwrap()).lines();
            for answer in [welcome(), list(names)] {
                lines.next().unwrap().unwrap();
                writeln!(stream, "{}", serde_json::to_string(&answer).unwrap()).unwrap();
            }
        };
        let daemon = thread::spawn(move || {
            let mut seen = Vec::new();
            for names in [&["app"][..], &["app", "web"]] {
                give(names);
                match updates.recv().unwrap() {
                    Message::Projects(list) => seen.push(list.projects.len()),
                    other => panic!("nothing else is told: {other:?}"),
                }
            }
            drop(updates);
            give(&[]);
            seen
        });

        super::watch_projects(&access, &told);

        assert_eq!(daemon.join().unwrap(), [1, 2]);
    }

    #[test]
    fn a_project_is_removed_only_if_the_daemon_does_not_have_it() {
        let no_answer = Response::error(ErrorCode::RequestFailed, "the list is broken");
        for (answer, expected) in [
            (list(&[]), true),
            (list(&["web"]), true),
            (list(&["web", "app"]), false),
            (no_answer, false),
        ] {
            let said = answer.clone();
            let daemon = FakeDaemon::start(move |_| Some(said.clone()));
            let removed = is_removed(&daemon.access, &name("app"));
            assert_eq!(removed, expected, "{answer:?}");
        }
        let home = TempHome::new();
        let access = Access::new(NookDir::new(home.nook_dir()));
        assert!(!is_removed(&access, &name("app")));
    }

    /// How often a thread follows the project `app` of a daemon that has the `projects` and
    /// ends each subscription at once. The space is gone with the second one, so that the
    /// thread ends in any case. The second number is how often it says that the project was
    /// removed.
    fn times_followed(projects: &'static [&'static str], somebody_listens: bool) -> (usize, usize) {
        let gone = Arc::new(AtomicBool::new(false));
        let times = Arc::new(AtomicUsize::new(0));
        let (no_space, counter) = (Arc::clone(&gone), Arc::clone(&times));
        let daemon = FakeDaemon::start(move |request| match request {
            Request::Subscribe { .. } => {
                if counter.fetch_add(1, Ordering::SeqCst) == 1 {
                    no_space.store(true, Ordering::Release);
                }
                None
            }
            Request::ListProjects { .. } => Some(list(projects)),
            other => panic!("nobody asks for that: {other:?}"),
        });
        let space = ToFollow {
            number: 7,
            project: name("app"),
            gone,
        };
        let (sender, receiver) = mpsc::channel();
        let listener = somebody_listens.then_some(receiver);
        let first = daemon.access.connect().unwrap();

        follow(&daemon.access, &space, Some(first), &sender);

        let refusals = listener.iter().flat_map(Receiver::try_iter).filter(|told| {
            let Message::Daemon(7, Update::Message(Response::Error { message, .. })) = told else {
                return false;
            };
            message == "the project was removed"
        });
        (times.load(Ordering::SeqCst), refusals.count())
    }

    #[test]
    fn a_lost_project_is_followed_again_only_if_it_is_there_and_somebody_listens() {
        assert_eq!(times_followed(&["app"], true), (2, 0));
        assert_eq!(times_followed(&["app"], false), (1, 0), "nobody listens");
        assert_eq!(times_followed(&["web"], true), (1, 1), "it is removed");
    }

    #[test]
    fn what_the_daemon_refuses_is_told_as_its_answer_and_not_as_a_loss() {
        let refusal = Response::error(ErrorCode::RequestFailed, "the disk is full");
        let answer = refusal.clone();
        let daemon = FakeDaemon::start(move |request| match request {
            Request::Subscribe { .. } => Some(answer.clone()),
            _ => Some(list(&["web"])),
        });
        let space = ToFollow {
            number: 7,
            project: name("app"),
            gone: Arc::default(),
        };
        let (sender, receiver) = mpsc::channel();

        follow(&daemon.access, &space, None, &sender);

        let told = receiver.try_recv().unwrap();
        let is_it = matches!(&told, Message::Daemon(7, Update::Message(it)) if *it == refusal);
        assert!(is_it, "{told:?}");
    }

    #[test]
    fn a_message_that_nobody_can_read_is_not_told_as_the_end_of_the_connection() {
        let (_home, listener, access) = silent_daemon();
        let connecting = thread::spawn(move || access.connect().unwrap());
        let (mut stream, _) = listener.accept().unwrap();
        let welcome = serde_json::to_string(&welcome()).unwrap();
        writeln!(stream, "{welcome}\nnonsense").unwrap();
        let connection = connecting.join().unwrap();

        let end = super::read(connection, "it ended", &name("app"), &|_| true);

        let Some(Update::Lost(why)) = end else {
            panic!("it goes on, or something else was told: {end:?}");
        };
        assert!(why.starts_with("expected ident"), "{why}");
    }

    #[test]
    fn a_request_to_another_machine_that_finds_no_daemon_names_the_machine() {
        let (_home, listener, local) = silent_daemon();
        let access = Access {
            machine: machine("build"),
            ..local
        };
        let failure = |answer: Option<Response>| {
            let came = connect(&access);
            let (stream, _) = listener.accept().unwrap();
            match answer {
                Some(answer) => greet(stream, &answer),
                None => drop(stream),
            }
            came.recv_timeout(LONG).unwrap().unwrap_err()
        };
        assert_eq!(failure(None), "no daemon runs on build");
        let other = "the nook on build has another version than this one; leave and open nook \
                     again";
        assert_eq!(failure(Some(of_another_version())), other);
        let hasty = Access {
            patience: Duration::ZERO,
            ..access
        };
        let late = hasty.connect().unwrap_err().to_string();
        assert_eq!(late, "the daemon on build does not answer");
    }

    #[test]
    fn a_project_of_another_machine_says_once_that_no_daemon_runs_there() {
        let (_home, listener, local) = silent_daemon();
        let access = Access {
            machine: machine("build"),
            ..local
        };
        let gone = Arc::new(AtomicBool::new(false));
        let space = ToFollow {
            number: 7,
            project: name("app"),
            gone: Arc::clone(&gone),
        };
        let (sender, receiver) = mpsc::channel();
        let thread = thread::spawn(move || follow(&access, &space, None, &sender));
        // No daemon answers two times, and then one does that ends the subscription.
        for _ in 0..2 {
            drop(listener.accept().unwrap());
        }
        greet(listener.accept().unwrap().0, &welcome());
        let said = || match receiver.recv_timeout(LONG).unwrap() {
            Message::Daemon(7, Update::Lost(why)) => why,
            other => panic!("something else was told: {other:?}"),
        };
        let nothing = "no daemon runs there; open nook again to start it";
        assert_eq!(said(), nothing);
        assert_eq!(said(), "the connection ended");
        gone.store(true, Ordering::Release);
        drop(listener);
        thread.join().unwrap();
    }

    #[test]
    fn a_thread_whose_space_is_gone_ends_by_itself_and_says_nothing_more() {
        let home = TempHome::new();
        let access = Access::new(NookDir::new(home.nook_dir()));
        let gone = Arc::new(AtomicBool::new(false));
        let space = ToFollow {
            number: 7,
            project: "app".parse().unwrap(),
            gone: Arc::clone(&gone),
        };
        let (sender, receiver) = mpsc::channel();
        let thread = thread::spawn(move || follow(&access, &space, None, &sender));

        // It tries the daemon, which is not there, and goes on trying.
        thread::sleep(Duration::from_millis(100));
        assert!(!thread.is_finished(), "it follows while its space is there");
        gone.store(true, Ordering::Release);

        let waited = Instant::now();
        while !thread.is_finished() {
            assert!(waited.elapsed() < Duration::from_secs(5), "it did not end");
            thread::sleep(Duration::from_millis(10));
        }
        thread.join().unwrap();
        assert!(receiver.try_recv().is_err(), "it said nothing after that");
    }

    #[test]
    fn a_thread_whose_space_was_gone_before_it_began_does_not_try_the_daemon() {
        let home = TempHome::new();
        let access = Access::new(NookDir::new(home.nook_dir()));
        let gone = Arc::new(AtomicBool::new(true));
        let space = ToFollow {
            number: 7,
            project: "app".parse().unwrap(),
            gone,
        };
        let (sender, receiver) = mpsc::channel();

        follow(&access, &space, None, &sender);

        assert!(receiver.try_recv().is_err());
        assert!(!home.nook_dir().exists(), "no daemon was tried or started");
    }
}
