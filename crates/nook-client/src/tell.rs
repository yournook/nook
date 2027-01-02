use std::io::BufReader;
use std::os::unix::net::UnixStream;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use nook_protocol::paths::NookDir;
use nook_protocol::protocol::{Request, Response};

use crate::exchange;

/// A daemon that works answers within a few milliseconds.
const ANSWERS_WITHIN: Duration = Duration::from_millis(300);

/// This is for a command that writes the registry without the daemon. Whatever the answer is, the
/// daemon has heard it.
pub fn tell_projects_changed(nook: &NookDir) {
    let _ = ask(nook, Request::RefreshProjects);
}

/// What the daemon says is wrong in `~/.nook/nook.toml`. `None` also if nobody is there to say it.
pub(crate) fn mistake_in_settings(nook: &NookDir) -> Option<String> {
    match ask(nook, Request::CheckSettings)? {
        Response::SettingsChecked { mistake } => mistake,
        // It is another version.
        _ => None,
    }
}

/// Nothing here fails or holds anybody up: no daemon is started, one that does not answer is not
/// waited for, and one of another version goes on as it was. There is no handshake, because that
/// would stop an older one that is idle.
fn ask(nook: &NookDir, request: Request) -> Option<Response> {
    let socket = nook.socket();
    let (told, heard) = mpsc::channel();
    // Connecting can take long too, if a daemon that hangs has many clients that wait.
    let asking = thread::Builder::new().spawn(move || {
        let Ok(stream) = UnixStream::connect(&socket) else {
            return;
        };
        if let Ok(answer) = exchange(&mut BufReader::new(stream), &request) {
            // Who asked may have gone on.
            let _ = told.send(answer);
        }
    });
    asking.ok()?;
    heard.recv_timeout(ANSWERS_WITHIN).ok()
}
