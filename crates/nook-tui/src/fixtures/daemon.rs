//! A daemon that a test answers for.

use std::io::{BufRead as _, BufReader, Write as _};
use std::os::unix::net::{UnixListener, UnixStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;

use nook_core::paths::NookDir;
use nook_core::protocol::{PROTOCOL_VERSION, Request, Response};
use nook_test_support::TempHome;

pub(crate) struct FakeDaemon {
    pub(crate) nook: NookDir,
    connections: Arc<AtomicUsize>,
    /// Only the socket is in it.
    _home: TempHome,
}

impl FakeDaemon {
    /// Answers each request with what `answer` gives. It closes the connection if that is
    /// nothing.
    pub(crate) fn start(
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
                serve(stream.unwrap(), &mut answer);
            }
        });
        Self {
            nook,
            connections,
            _home: home,
        }
    }

    /// How many connections there were.
    pub(crate) fn connections(&self) -> usize {
        self.connections.load(Ordering::SeqCst)
    }
}

fn serve(stream: UnixStream, answer: &mut impl FnMut(Request) -> Option<Response>) {
    let mut writer = stream.try_clone().unwrap();
    for line in BufReader::new(stream).lines().map_while(Result::ok) {
        let request = serde_json::from_str(&line).unwrap();
        let response = match request {
            Request::Hello { .. } => Some(Response::Welcome {
                protocol: PROTOCOL_VERSION,
                version: "0.0.0".to_owned(),
            }),
            request => answer(request),
        };
        let Some(response) = response else { return };
        let line = serde_json::to_string(&response).unwrap();
        // The client may be gone.
        let _ = writeln!(writer, "{line}");
    }
}
