use std::io::{BufRead as _, BufReader, Write as _};
use std::os::unix::net::{UnixListener, UnixStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;

use nook_protocol::paths::NookDir;
use nook_protocol::protocol::{ErrorCode, PROTOCOL_VERSION, Request, Response};
use nook_test_support::TempHome;

use crate::daemon::{Access, Accesses};
use crate::machine::MachineId;

pub(crate) struct FakeDaemon {
    pub(crate) access: Access,
    connections: Arc<AtomicUsize>,
    /// Only the socket is in it.
    _home: TempHome,
}

impl FakeDaemon {
    /// Closes the connection if `answer` gives nothing.
    pub(crate) fn start(answer: impl FnMut(Request) -> Option<Response> + Send + 'static) -> Self {
        Self::greeting(welcome(), answer)
    }

    /// It only refuses the handshake, and does not stop then, so that a test can count the
    /// handshakes.
    pub(crate) fn of_another_version() -> Self {
        Self::greeting(of_another_version(), |_| None)
    }

    /// Answers the handshake with `greeting`.
    fn greeting(
        greeting: Response,
        mut answer: impl FnMut(Request) -> Option<Response> + Send + 'static,
    ) -> Self {
        let home = TempHome::new();
        std::fs::create_dir_all(home.nook_dir()).unwrap();
        let nook = NookDir::new(home.nook_dir());
        let listener = UnixListener::bind(nook.socket()).unwrap();
        let connections = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&connections);
        thread::spawn(move || {
            for stream in listener.incoming() {
                counter.fetch_add(1, Ordering::SeqCst);
                serve(stream.unwrap(), &greeting, &mut answer);
            }
        });
        Self {
            access: Access::new(MachineId::FIRST, nook),
            connections,
            _home: home,
        }
    }

    pub(crate) fn accesses(&self) -> Accesses {
        Accesses::from([(MachineId::FIRST, self.access.clone())])
    }

    pub(crate) fn connections(&self) -> usize {
        self.connections.load(Ordering::SeqCst)
    }
}

pub(crate) fn welcome() -> Response {
    Response::Welcome {
        protocol: PROTOCOL_VERSION,
        version: "0.0.0".to_owned(),
    }
}

/// From an idle daemon of an older version.
pub(crate) fn of_another_version() -> Response {
    let code = ErrorCode::VersionMismatch {
        daemon_protocol: PROTOCOL_VERSION - 1,
        client_protocol: PROTOCOL_VERSION,
        active_tasks: 0,
    };
    Response::error(code, "another version")
}

pub(crate) fn greet(stream: UnixStream, greeting: &Response) {
    serve(stream, greeting, &mut |_| None);
}

fn serve(
    stream: UnixStream,
    greeting: &Response,
    answer: &mut impl FnMut(Request) -> Option<Response>,
) {
    let mut writer = stream.try_clone().unwrap();
    for line in BufReader::new(stream).lines().map_while(Result::ok) {
        let request = serde_json::from_str(&line).unwrap();
        let response = match request {
            Request::Hello { .. } => Some(greeting.clone()),
            request => answer(request),
        };
        let Some(response) = response else { return };
        let line = serde_json::to_string(&response).unwrap();
        // The client may be gone.
        let _ = writeln!(writer, "{line}");
    }
}
