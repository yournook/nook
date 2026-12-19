//! The thread that follows the daemon.

use std::io;
use std::sync::mpsc::Sender;
use std::thread;
use std::time::Duration;

use nook_client::{Attempt, Connection, attempt};
use nook_core::paths::NookDir;
use nook_core::project::ProjectName;
use nook_core::protocol::Response;

use crate::Message;
use crate::app::Update;

/// How long to wait before the daemon is tried again.
const RETRY: Duration = Duration::from_millis(500);

/// Follows `project` on `first`. After a loss it tries the daemon again, never
/// starting one, and follows from a snapshot, which is all that the board
/// needs. Ends when the UI is gone. A daemon of another version is not tried
/// again, because each handshake with an idle one stops it.
pub(crate) fn follow(
    nook: &NookDir,
    project: &ProjectName,
    first: Connection,
    updates: &Sender<Message>,
) {
    let tell = |update| updates.send(Message::Daemon(update)).is_ok();
    let mut connection = Some(first);
    let mut told = None::<String>;
    loop {
        if let Some(connection) = connection.take() {
            let Some(reason) = read(connection, project, &tell) else {
                return;
            };
            told = Some(reason.clone());
            if !tell(Update::Lost(reason)) {
                return;
            }
        }
        thread::sleep(RETRY);
        match attempt(nook) {
            Ok(Attempt::Ready(ready)) => connection = Some(ready),
            Ok(Attempt::NotRunning | Attempt::Stopping) => {}
            Ok(Attempt::OtherVersion { .. }) => {
                tell(Update::OtherVersion);
                // The screen says what to do. The thread stays, because a
                // thread that ends is taken for a failure.
                loop {
                    thread::park();
                }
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
