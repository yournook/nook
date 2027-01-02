//! Over real sockets on 127.0.0.1, with a daemon that is made up.

use std::fs;
use std::io::{BufRead as _, BufReader, Write as _};
use std::net::TcpStream;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::{Duration, Instant};

use nook_client::{Attempt, Connection, attempt_over};
use nook_protocol::protocol::{
    ErrorCode, ListedProject, PROTOCOL_VERSION, Place, ProjectList, Request, Response, Snapshot,
};
use nook_protocol::task::TaskState;
use nook_protocol::task::samples::task;
use tempfile::TempDir;

use crate::host::lock;
use crate::*;

mod devices;
mod lines;
mod link;
mod pairing;
mod revoking;
mod store;
mod talking;

/// Longer than anything here takes. Only a test that fails waits for it.
const PATIENCE: Duration = Duration::from_secs(20);

fn soon() -> Instant {
    Instant::now() + PATIENCE
}

/// What the daemon got on one of its connections.
#[derive(Debug, PartialEq, Eq)]
enum Got {
    Line(String),
    /// The client has closed, or a part of a line came last.
    End,
}

struct Fake {
    dir: TempDir,
    got: Receiver<Got>,
    /// The devices whose terminals it was told to close.
    closed: Receiver<Option<String>>,
    /// It closes none of them.
    refuses: Arc<AtomicBool>,
    changed: Receiver<()>,
    change: Sender<()>,
}

/// The answer to [`Request::ReadText`] has so many long lines, and then a short one.
const LARGE: usize = 400;

impl Fake {
    fn new() -> Self {
        Self::speaking(PROTOCOL_VERSION)
    }

    fn speaking(version: u32) -> Self {
        let fake = Self::without_daemon();
        let listener = UnixListener::bind(fake.socket()).unwrap();
        let (tell, got) = mpsc::channel();
        let (close, closed) = mpsc::channel();
        let refuses = Arc::clone(&fake.refuses);
        thread::spawn(move || {
            for client in listener.incoming() {
                let (client, tell, close) = (client.unwrap(), tell.clone(), close.clone());
                let refuses = Arc::clone(&refuses);
                thread::spawn(move || answer(&client, version, &tell, (&close, &refuses)));
            }
        });
        Self {
            got,
            closed,
            ..fake
        }
    }

    fn without_daemon() -> Self {
        let (_, got) = mpsc::channel();
        let (_, closed) = mpsc::channel();
        let (change, changed) = mpsc::channel();
        // The path of a socket may not be long.
        let dir = tempfile::tempdir_in("/tmp").unwrap();
        let fake = Self {
            dir,
            got,
            closed,
            refuses: Arc::default(),
            changed,
            change,
        };
        fs::create_dir(fake.files()).unwrap();
        // The system chooses a port, so that tests do not take those of each other.
        let kept = r#"{"is_on":false,"port":0,"devices":[]}"#;
        fs::write(fake.files().join("devices.json"), kept).unwrap();
        fake
    }

    fn socket(&self) -> PathBuf {
        self.dir.path().join("daemon.sock")
    }

    fn files(&self) -> PathBuf {
        self.dir.path().join("link")
    }

    fn open(&self) -> Result<Host> {
        let settings = HostSettings {
            dir: self.files(),
            daemon: self.socket(),
            name: "My \u{202e}Mac".to_owned(),
            only_this_computer: true,
        };
        let change = self.change.clone();
        Host::open(settings, move || {
            // Nobody listens at the end of a test.
            let _ = change.send(());
        })
    }

    fn host(&self) -> Host {
        let host = self.open().unwrap();
        host.start().unwrap();
        host
    }

    /// The next line on any connection, apart from a hello.
    fn line(&self) -> String {
        match self.next() {
            Got::Line(line) => line,
            Got::End => panic!("the client has closed"),
        }
    }

    fn next(&self) -> Got {
        let deadline = soon();
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match self.got.recv_timeout(left).unwrap() {
                Got::Line(line) if line.contains(r#""type":"hello""#) => {}
                got => return got,
            }
        }
    }

    /// Looks after each change that the host tells.
    fn until(&self, is_so: impl Fn() -> bool) {
        let deadline = soon();
        while !is_so() {
            let left = deadline.saturating_duration_since(Instant::now());
            self.changed.recv_timeout(left).expect("it changes in time");
        }
    }
}

fn answer(
    mut client: &UnixStream,
    version: u32,
    tell: &Sender<Got>,
    (close, refuses): (&Sender<Option<String>>, &AtomicBool),
) {
    let mut lines = BufReader::new(client);
    let mut say = |response: &Response| {
        let mut line = serde_json::to_vec(response).unwrap();
        line.push(b'\n');
        // A test can have closed the connection on purpose.
        let _ = client.write_all(&line);
    };
    let mut is_greeted = false;
    loop {
        let mut line = String::new();
        let read = lines.read_line(&mut line);
        if read.is_err() || !line.ends_with('\n') {
            // Nobody listens at the end of a test.
            let _ = tell.send(Got::End);
            return;
        }
        let request = serde_json::from_str(&line);
        if let Ok(Request::CloseTerminalsOfDevices { only }) = request {
            if !is_greeted {
                say(&Response::error(
                    ErrorCode::HandshakeRequired,
                    "hello first",
                ));
                return;
            }
            let _ = close.send(only);
            say(&if refuses.load(Ordering::Relaxed) {
                Response::error(ErrorCode::RequestFailed, "it cannot")
            } else {
                Response::TerminalClosed { was_open: true }
            });
            return;
        }
        let _ = tell.send(Got::Line(line.trim_end().to_owned()));
        is_greeted |= matches!(request, Ok(Request::Hello { protocol }) if protocol == version);
        match request {
            Ok(Request::Hello { protocol }) if protocol == version => say(&Response::Welcome {
                protocol,
                version: "0.1.0".to_owned(),
            }),
            Ok(Request::Hello { protocol }) => {
                let code = ErrorCode::VersionMismatch {
                    daemon_protocol: version,
                    client_protocol: protocol,
                    active_tasks: 3,
                };
                say(&Response::error(code, "another version"));
            }
            Ok(Request::Ping) => say(&Response::Pong),
            Ok(Request::ReadText { .. }) => {
                for _ in 0..LARGE {
                    say(&Response::error(
                        ErrorCode::RequestFailed,
                        "x".repeat(50_000),
                    ));
                }
                say(&Response::Pong);
            }
            Ok(Request::WatchProjects) => say(&projects()),
            Ok(Request::Subscribe { project, .. }) => {
                let mut task = task(TaskState::Running);
                task.interactive = true;
                let tasks = vec![task];
                let news = Box::new(Response::Snapshot(Snapshot { seq: 5, tasks }));
                say(&Response::Followed { project, news });
            }
            Ok(Request::Attach { size, .. }) => {
                say(&Response::SessionResized(size));
                say(&Response::SessionCaughtUp);
            }
            // What takes over the connection, and the input after it, has no answer.
            _ => {}
        }
    }
}

fn projects() -> Response {
    let project = serde_json::json!({
        "name": "app", "display_name": "app", "git_dir": "/home/me/app/.git",
    });
    Response::Projects(ProjectList {
        projects: vec![ListedProject {
            project: serde_json::from_value(project).unwrap(),
            label: "app".to_owned(),
        }],
        groups: Vec::new(),
        place: Place::Elsewhere,
        home: None,
    })
}

fn paired(host: &Host) -> (PrivateKey, ComputerRecord) {
    let key = PrivateKey::generate().unwrap();
    let record = pair(&invitation(host), &key, "My phone").unwrap();
    (key, record)
}

fn invitation(host: &Host) -> Invitation {
    host.make_code().unwrap().link().parse().unwrap()
}

fn remote(host: &Host) -> RemoteComputer {
    let (key, record) = paired(host);
    RemoteComputer::new(key, record, |_| {})
}

fn ready(stream: UnixStream) -> Connection {
    match attempt_over(stream, PATIENCE).unwrap() {
        Attempt::Ready(connection) => connection,
        other => panic!("{other:?}"),
    }
}

fn count(host: &Host) -> usize {
    lock(&host.shared.inner).connections.len()
}

/// Past the handshakes, for lines that no client of ours would send.
struct Raw(BufReader<UnixStream>);

impl Raw {
    fn new(computer: &RemoteComputer) -> Self {
        let stream = computer.connect().unwrap();
        stream.set_read_timeout(Some(PATIENCE)).unwrap();
        Self(BufReader::new(stream))
    }

    fn send(&mut self, line: &str) {
        let line = format!("{line}\n");
        self.0.get_mut().write_all(line.as_bytes()).unwrap();
    }

    /// `None` at the end.
    fn answer(&mut self) -> Option<Response> {
        let mut line = String::new();
        match self.0.read_line(&mut line).unwrap() {
            0 => None,
            _ => Some(serde_json::from_str(&line).unwrap()),
        }
    }
}

fn tcp(host: &Host) -> TcpStream {
    let State::On { port } = host.state() else {
        panic!("it listens");
    };
    TcpStream::connect(("127.0.0.1", port)).unwrap()
}
