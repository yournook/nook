//! A daemon that a test answers for.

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
    /// Answers each request with what `answer` gives. It closes the connection if that is
    /// nothing.
    pub(crate) fn start(answer: impl FnMut(Request) -> Option<Response> + Send + 'static) -> Self {
        Self::greeting(welcome(), answer)
    }

    /// One of an older version, which only refuses the handshake. It does not stop then, so
    /// that a test can count the handshakes.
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

    /// The way to it, as the only machine.
    pub(crate) fn accesses(&self) -> Accesses {
        Accesses::from([(MachineId::FIRST, self.access.clone())])
    }

    /// How many connections there were.
    pub(crate) fn connections(&self) -> usize {
        self.connections.load(Ordering::SeqCst)
    }
}

/// What a daemon of this version answers to the handshake.
pub(crate) fn welcome() -> Response {
    Response::Welcome {
        protocol: PROTOCOL_VERSION,
        version: "0.0.0".to_owned(),
    }
}

/// What an idle daemon of an older version answers to the handshake.
pub(crate) fn of_another_version() -> Response {
    let code = ErrorCode::VersionMismatch {
        daemon_protocol: PROTOCOL_VERSION - 1,
        client_protocol: PROTOCOL_VERSION,
        active_tasks: 0,
    };
    Response::error(code, "another version")
}

/// Answers the handshake on `stream` with `greeting`, and nothing after it.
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
