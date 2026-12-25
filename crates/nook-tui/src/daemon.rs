//! The threads that follow the daemon: one for each project, and one for the usage.

use std::io;
use std::sync::atomic::Ordering;
use std::sync::mpsc::Sender;
use std::sync::{Mutex, PoisonError};
use std::thread;
use std::time::Duration;

use anyhow::bail;
use nook_client::{Attempt, Connection, attempt};
use nook_core::paths::NookDir;
use nook_core::project::ProjectName;
use nook_core::protocol::{ListedProject, Response};

use crate::Message;
use crate::app::Update;
use crate::space::ToFollow;

/// How long to wait before the daemon is tried again.
const RETRY: Duration = Duration::from_millis(500);

/// Whether the daemon belongs to another version of nook, which the threads of all
/// projects share. A handshake with an idle daemon of an older version stops it,
/// so once one thread has seen another version, no other tries.
pub(crate) type OtherVersion = Mutex<bool>;

/// What the user reads if a request finds a daemon of another version.
pub(crate) const RUNS_OTHER_VERSION: &str =
    "nook was updated and the daemon runs another version; leave and open nook again";

/// Connects for something that the user asked for. Never starts a daemon, like the rest of
/// the UI.
pub(crate) fn connect(nook: &NookDir) -> anyhow::Result<Connection> {
    match attempt(nook)? {
        Attempt::Ready(connection) => Ok(connection),
        Attempt::NotRunning | Attempt::Stopping => bail!("the daemon does not run"),
        Attempt::OtherVersion { .. } => bail!(RUNS_OTHER_VERSION),
    }
}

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
    nook: &NookDir,
    space: &ToFollow,
    first: Option<Connection>,
    other_version: &OtherVersion,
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
            if !tell(Update::Lost(reason)) || is_removed(nook, other_version, project) {
                return;
            }
        }
        if std::mem::replace(&mut waits, true) {
            thread::sleep(RETRY);
        }
        if is_gone() {
            return;
        }
        match try_the_daemon(nook, other_version) {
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
pub(crate) fn watch_usage(nook: &NookDir, other_version: &OtherVersion, updates: &Sender<Message>) {
    loop {
        // What goes wrong is told by the threads that follow the projects.
        match try_the_daemon(nook, other_version) {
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

/// Makes one try at the daemon. The lock is held during it, so that after a
/// handshake with a daemon of another version, which may stop it, no thread makes
/// another.
fn try_the_daemon(nook: &NookDir, other_version: &OtherVersion) -> anyhow::Result<Tried> {
    let mut seen = other_version.lock().unwrap_or_else(PoisonError::into_inner);
    if *seen {
        return Ok(Tried::OtherVersion);
    }
    Ok(match attempt(nook)? {
        Attempt::Ready(ready) => Tried::Ready(ready),
        Attempt::NotRunning | Attempt::Stopping => Tried::Nothing,
        Attempt::OtherVersion { .. } => {
            *seen = true;
            Tried::OtherVersion
        }
    })
}

/// Whether the daemon says that there is no project with this name. It refuses to
/// follow such a project. That it does not say which projects there are is not an
/// answer.
fn is_removed(nook: &NookDir, other_version: &OtherVersion, project: &ProjectName) -> bool {
    let Ok(Tried::Ready(mut daemon)) = try_the_daemon(nook, other_version) else {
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
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::mpsc;
    use std::sync::{Arc, Mutex};
    use std::thread;
    use std::time::{Duration, Instant};

    use nook_core::paths::NookDir;
    use nook_core::protocol::{ErrorCode, ListedProject, Place, ProjectList, Response};
    use nook_test_support::TempHome;

    use super::{follow, is_removed};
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
            let removed = is_removed(&daemon.nook, &Mutex::new(false), &name("app"));
            assert_eq!(removed, expected, "{answer:?}");
        }
        let home = TempHome::new();
        let nook = NookDir::new(home.nook_dir());
        assert!(!is_removed(&nook, &Mutex::new(false), &name("app")));
    }

    #[test]
    fn a_thread_whose_space_is_gone_ends_by_itself_and_says_nothing_more() {
        let home = TempHome::new();
        let nook = NookDir::new(home.nook_dir());
        let gone = Arc::new(AtomicBool::new(false));
        let space = ToFollow {
            number: 7,
            project: "app".parse().unwrap(),
            gone: Arc::clone(&gone),
        };
        let (sender, receiver) = mpsc::channel();
        let other_version = Arc::new(Mutex::new(false));
        let thread = thread::spawn(move || follow(&nook, &space, None, &other_version, &sender));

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
        let nook = NookDir::new(home.nook_dir());
        let gone = Arc::new(AtomicBool::new(true));
        let space = ToFollow {
            number: 7,
            project: "app".parse().unwrap(),
            gone,
        };
        let (sender, receiver) = mpsc::channel();

        follow(&nook, &space, None, &Mutex::new(false), &sender);

        assert!(receiver.try_recv().is_err());
        assert!(!home.nook_dir().exists(), "no daemon was tried or started");
    }
}
