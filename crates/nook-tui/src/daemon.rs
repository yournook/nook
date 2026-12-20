//! The threads that follow the daemon, one for each project.

use std::io;
use std::sync::mpsc::Sender;
use std::sync::{Mutex, PoisonError};
use std::thread;
use std::time::Duration;

use nook_client::{Attempt, Connection, attempt};
use nook_core::Error;
use nook_core::paths::NookDir;
use nook_core::project::{ProjectName, Registry};
use nook_core::protocol::Response;

use crate::Message;
use crate::app::Update;

/// How long to wait before the daemon is tried again.
const RETRY: Duration = Duration::from_millis(500);

/// Whether the daemon belongs to another version of nook, which the threads of all
/// projects share. Each handshake with an idle daemon of another version stops it,
/// so once one thread has seen that, no other tries.
pub(crate) type OtherVersion = Mutex<bool>;

/// What one try at the daemon found.
enum Tried {
    Ready(Connection),
    /// The daemon is not there, or goes away.
    Nothing,
    OtherVersion,
}

/// Follows the project of the space `number` on `first`, or on a connection of its
/// own that it makes at once if there is no first. After a loss it tries the daemon
/// again, never starting one, and follows from a snapshot, which is all that the
/// board needs.
///
/// Ends for good when the UI is gone, when the daemon belongs to another version
/// of nook, because the screen says what to do, or when the project is not
/// registered anymore. The thread that runs it does not report that as a failure.
pub(crate) fn follow(
    nook: &NookDir,
    (number, project): (u64, &ProjectName),
    first: Option<Connection>,
    other_version: &OtherVersion,
    updates: &Sender<Message>,
) {
    let tell = |update| updates.send(Message::Daemon(number, update)).is_ok();
    let mut waits = first.is_some();
    let mut connection = first;
    let mut told = None::<String>;
    loop {
        if let Some(connection) = connection.take() {
            let Some(reason) = read(connection, project, &tell) else {
                return;
            };
            told = Some(reason.clone());
            if !tell(Update::Lost(reason)) || is_removed(nook, project) {
                return;
            }
        }
        if std::mem::replace(&mut waits, true) {
            thread::sleep(RETRY);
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

/// Makes one try at the daemon. The lock is held during it, so that after a
/// handshake with a daemon of another version, which stops it, no thread makes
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

/// Whether the registry says that there is no project with this name. The daemon
/// refuses to follow such a project. Any other trouble with the registry is not an
/// answer.
fn is_removed(nook: &NookDir, project: &ProjectName) -> bool {
    let found = Registry::load(nook).and_then(|registry| registry.find_by_name(project));
    matches!(found, Err(Error::ProjectNotFound { .. }))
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
    use std::fs;

    use nook_core::paths::NookDir;
    use nook_test_support::TempHome;

    use super::is_removed;

    #[test]
    fn a_project_is_removed_only_if_the_registry_does_not_have_it() {
        let home = TempHome::new();
        let nook = NookDir::new(home.nook_dir());
        fs::create_dir_all(home.nook_dir()).unwrap();
        let name = |name: &str| name.parse().unwrap();
        assert!(is_removed(&nook, &name("app")), "there is no registry");

        fs::write(
            home.nook_dir().join("projects.toml"),
            "[projects.app]\ngit_dir = \"/code/app/.git\"\n",
        )
        .unwrap();
        assert!(!is_removed(&nook, &name("app")));
        assert!(is_removed(&nook, &name("web")));

        fs::write(home.nook_dir().join("projects.toml"), "projects = 1\n").unwrap();
        assert!(
            !is_removed(&nook, &name("app")),
            "a registry that cannot be read says nothing"
        );
    }
}
