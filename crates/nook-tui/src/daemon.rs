//! The threads that follow the daemon: one for each project, and one for the usage.

use std::sync::atomic::Ordering;
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;
use std::{fmt, io, thread};

use anyhow::bail;
use nook_client::{Attempt, Connection};
use nook_core::paths::NookDir;
use nook_core::project::ProjectName;
use nook_core::protocol::{ListedProject, Response};

use crate::Message;
use crate::app::Update;
use crate::space::ToFollow;

/// How long to wait before the daemon is tried again.
const RETRY: Duration = Duration::from_millis(500);

/// The only way from the UI to the daemon, which all threads share. It never starts a daemon.
///
/// A handshake with an idle daemon of an older version stops it, so once one thread has seen
/// another version, no other tries. No thread has to think of that: `clippy.toml` refuses
/// every other way to connect in this crate.
#[derive(Debug, Clone)]
pub(crate) struct Access {
    nook: NookDir,
    /// Whether the daemon belongs to another version of nook.
    other_version: Arc<Mutex<bool>>,
}

impl Access {
    pub(crate) fn new(nook: NookDir) -> Self {
        Self {
            nook,
            other_version: Arc::default(),
        }
    }

    /// Connects for something that the user asked for.
    pub(crate) fn connect(&self) -> anyhow::Result<Connection> {
        match self.attempt()? {
            Tried::Ready(connection) => Ok(connection),
            Tried::Nothing => bail!("the daemon does not run"),
            Tried::OtherVersion => Err(OtherVersion.into()),
        }
    }

    /// Makes one try at the daemon. The lock is held during it, so that after a handshake
    /// with a daemon of another version, which may stop it, no thread makes another.
    fn attempt(&self) -> anyhow::Result<Tried> {
        let mut seen = { self.other_version.lock() }.unwrap_or_else(PoisonError::into_inner);
        if *seen {
            return Ok(Tried::OtherVersion);
        }
        #[expect(clippy::disallowed_methods, reason = "this is the only way")]
        let attempt = nook_client::attempt(&self.nook)?;
        Ok(match attempt {
            Attempt::Ready(ready) => Tried::Ready(ready),
            Attempt::NotRunning | Attempt::Stopping => Tried::Nothing,
            Attempt::OtherVersion { .. } => {
                *seen = true;
                Tried::OtherVersion
            }
        })
    }
}

/// The error of a request that finds a daemon of another version. It stays until the user
/// opens nook again.
#[derive(Debug)]
pub(crate) struct OtherVersion;

impl fmt::Display for OtherVersion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(
            "nook was updated and the daemon runs another version; leave and open nook again",
        )
    }
}

impl std::error::Error for OtherVersion {}

/// What one try at the daemon found.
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
            let Some(reason) = read(connection, project, &tell) else {
                return;
            };
            told = Some(reason.clone());
            if !tell(Update::Lost(reason)) || is_removed(access, project) {
                return;
            }
        }
        if std::mem::replace(&mut waits, true) {
            thread::sleep(RETRY);
        }
        if is_gone() {
            return;
        }
        match access.attempt() {
            Ok(Tried::Ready(ready)) => connection = Some(ready),
            Ok(Tried::Nothing) => {}
            Ok(Tried::OtherVersion) => {
                tell(Update::OtherVersion);
                return;
            }
            Err(error) => {
                let reason = format!("{error:#}");
                if told.as_deref() != Some(&reason) {
                    told = Some(reason.clone());
                    if !tell(Update::Lost(reason)) {
                        return;
                    }
                }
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
                    while let Ok(Response::Usage { usages }) = messages.next() {
                        if updates.send(Message::Usage(Some(usages))).is_err() {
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

/// Passes on the messages of a subscription until it is lost. Returns why, or
/// `None` if the UI is gone.
fn read(
    connection: Connection,
    project: &ProjectName,
    tell: &impl Fn(Update) -> bool,
) -> Option<String> {
    let mut subscription = match connection.subscribe(project.clone()) {
        Ok(subscription) => subscription,
        Err(error) => return Some(format!("{error:#}")),
    };
    loop {
        match subscription.next() {
            Ok(Response::Error { message, .. }) => return Some(message),
            Ok(message) => {
                if !tell(Update::Message(message)) {
                    return None;
                }
            }
            Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => {
                return Some("the daemon closed the connection".to_owned());
            }
            Err(error) => return Some(error.to_string()),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::mpsc;
    use std::thread;
    use std::time::{Duration, Instant};

    use nook_core::paths::NookDir;
    use nook_core::protocol::{ErrorCode, ListedProject, Place, ProjectList, Response};
    use nook_test_support::TempHome;

    use super::{Access, follow, is_removed};
    use crate::fixtures::{FakeDaemon, name, project};
    use crate::space::ToFollow;

    #[test]
    fn a_project_is_removed_only_if_the_daemon_does_not_have_it() {
        let list = |names: &[&str]| {
            let listed = names.iter().map(|&name| ListedProject {
                project: project(name),
                label: name.to_owned(),
            });
            Response::Projects(ProjectList {
                projects: listed.collect(),
                place: Place::Elsewhere,
                home: None,
            })
        };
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
