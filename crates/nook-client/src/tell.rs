//! Telling a daemon that a command has changed the registry itself.

use std::io::{self, BufReader};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use nook_protocol::paths::NookDir;
use nook_protocol::protocol::Request;

use crate::exchange;

/// How long a command waits until the daemon has heard it. One that works answers within a few
/// milliseconds.
const TELL_WITHIN: Duration = Duration::from_millis(300);

/// Tells the daemon that runs for `nook` that the registered projects have changed, so that
/// every terminal UI shows them at once.
///
/// It is for a command that writes the registry without the daemon. Such a command has done
/// its work already, so nothing here fails or holds it up: no daemon is started, one that does
/// not answer is not waited for, and one of another version goes on as it was. There is no
/// handshake, because that would stop an older one that is idle.
pub fn tell_projects_changed(nook: &NookDir) {
    let socket = nook.socket();
    let (told, heard) = mpsc::channel();
    // Connecting can take long too, if a daemon that hangs has many clients that wait.
    let telling = thread::Builder::new().spawn(move || {
        let _ = tell(&socket);
        // The command may have gone on.
        let _ = told.send(());
    });
    if telling.is_ok() {
        let _ = heard.recv_timeout(TELL_WITHIN);
    }
}

/// Whatever the answer is, the daemon has heard it.
fn tell(socket: &Path) -> io::Result<()> {
    let mut reader = BufReader::new(UnixStream::connect(socket)?);
    exchange(&mut reader, &Request::RefreshProjects).map(drop)
}
