//! The client side of the daemon protocol. The functions block: a client needs no async runtime to
//! talk to the daemon.

pub mod by_hand;
pub mod clock;
pub mod data_dir;
mod hint;
pub mod history;
pub mod lead;
mod lock_holder;
mod patience;
pub mod places;
mod refusal;
pub mod ssh;
mod task_text;
mod tell;
pub mod text;
pub mod ui_settings;
pub mod update;

use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::{Arc, mpsc};
use std::thread::{self, sleep};
use std::time::{Duration, Instant};

use anyhow::{Context, anyhow, bail};
use nook_protocol::account::{AccountList, AccountName};
use nook_protocol::chat::AgentOf;
use nook_protocol::config::Kind;
use nook_protocol::paths::NookDir;
use nook_protocol::project::ProjectName;
use nook_protocol::protocol::{
    ErrorCode, ListedProject, PROTOCOL_VERSION, ProjectKey, ProjectList, Request, Response,
    SessionInput, SessionPlace,
};
use nook_protocol::status::{TaskDetails, TaskReport};
use nook_protocol::task::TaskId;
use nook_protocol::terminal::TerminalSize;
use nook_protocol::timeline::Timeline;
use rustix::io::Errno;
use rustix::process::{Pid, Signal, kill_process};

pub use lock_holder::LockHolder;
pub use patience::NotWanted;
use patience::Patience;
pub use refusal::{Refusal, unexpected};
pub use ssh::Address;
use ssh::Host;
pub use task_text::TextReader;
pub use tell::tell_projects_changed;

/// The exit code of `nook daemon run` when another daemon holds the lock.
pub const EXIT_ALREADY_RUNNING: u8 = 3;

/// How long [`connect`] waits for a daemon, and how long a handshake may take. The daemon shares it
/// out among what it waits for.
pub use nook_protocol::start_time::START_TIMEOUT;

/// A daemon may first have to finish starting, and each step that ends process groups gives them
/// several seconds.
const STOP_TIMEOUT: Duration = Duration::from_secs(60);

const POLL_INTERVAL: Duration = Duration::from_millis(20);

#[derive(Debug)]
pub struct Connection {
    reader: BufReader<UnixStream>,
    /// The machine of the daemon, if it is another one.
    host: Option<Host>,
    /// Whether something else carries it to the daemon, see [`attempt_over`]. That can break while
    /// the daemon goes on.
    is_carried: bool,
    pub protocol: u32,
    pub version: String,
}

impl Connection {
    pub fn request(&mut self, request: &Request) -> anyhow::Result<Response> {
        self.request_while(request, || true)
    }

    /// Gives up as soon as `goes_on` says no. The connection is of no use after that.
    pub(crate) fn request_while(
        &mut self,
        request: &Request,
        goes_on: impl FnMut() -> bool,
    ) -> anyhow::Result<Response> {
        let answer = Patience::for_answer(request).exchange(&mut self.reader, request, goes_on);
        let answer = answer.map_err(|error| {
            let what = no_answer(self.host.as_ref(), self.is_carried, &error);
            anyhow::Error::new(error).context(what)
        })?;
        Ok(for_machine(self.host.as_ref(), answer))
    }

    pub fn request_task(&mut self, request: &Request) -> anyhow::Result<TaskReport> {
        match self.request(request)? {
            Response::Task(task) => Ok(task),
            other => Err(unexpected(other)),
        }
    }

    pub fn task_details(
        &mut self,
        project: ProjectName,
        id: TaskId,
    ) -> anyhow::Result<TaskDetails> {
        self.show_task(project, id, false)
    }

    /// The daemon asks no Git what is in the worktree and on the branch now.
    pub fn recorded_details(
        &mut self,
        project: ProjectName,
        id: TaskId,
    ) -> anyhow::Result<TaskDetails> {
        self.show_task(project, id, true)
    }

    fn show_task(
        &mut self,
        project: ProjectName,
        task: TaskId,
        only_recorded: bool,
    ) -> anyhow::Result<TaskDetails> {
        let request = Request::ShowTask {
            project,
            task,
            only_recorded,
        };
        match self.request(&request)? {
            Response::TaskDetails(details) => Ok(*details),
            other => Err(unexpected(other)),
        }
    }

    /// Gives up as soon as `goes_on` says no. The connection is of no use after that.
    pub fn task_history(
        &mut self,
        project: ProjectName,
        id: TaskId,
        goes_on: impl FnMut() -> bool,
    ) -> anyhow::Result<Timeline> {
        let request = Request::ShowHistory { project, task: id };
        match self.request_while(&request, goes_on)? {
            Response::TaskHistory(history) => Ok(history),
            other => Err(unexpected(other)),
        }
    }

    pub fn find_project(&mut self, key: ProjectKey) -> anyhow::Result<ListedProject> {
        match self.request(&Request::FindProject { key })? {
            Response::Project(project) => Ok(project),
            other => Err(unexpected(other)),
        }
    }

    pub fn projects(&mut self, dir: Option<PathBuf>) -> anyhow::Result<ProjectList> {
        match self.request(&Request::ListProjects { dir })? {
            Response::Projects(projects) => Ok(projects),
            other => Err(unexpected(other)),
        }
    }

    /// The returned [`Following`] asks for the projects, none at first. Each message is a
    /// [`Response::Followed`]. The connection is used up.
    pub fn follow_projects(self) -> anyhow::Result<(Subscription, Following)> {
        let following = Following(self.second_handle()?);
        Ok((self.into_subscription(), following))
    }

    /// The connection is used up.
    pub fn watch_usage(self) -> anyhow::Result<Subscription> {
        self.follow(&Request::WatchUsage)
    }

    /// The connection is used up.
    pub fn watch_projects(self) -> anyhow::Result<Subscription> {
        self.follow(&Request::WatchProjects)
    }

    /// The connection is used up. A refusal of the daemon is the first message. What is written is
    /// not read, so the writer is only there to leave.
    pub fn follow_chat(
        self,
        of: AgentOf,
        last: usize,
    ) -> anyhow::Result<(Subscription, SessionWriter)> {
        self.type_in(&Request::FollowChat { of, last })
    }

    /// Goes on with the output at `place`, which is the [`Subscription::place`] of an earlier
    /// connection. The connection is used up, and a refusal of the daemon is the first message.
    pub fn attach_at(
        self,
        of: AgentOf,
        size: TerminalSize,
        place: SessionPlace,
    ) -> anyhow::Result<(Subscription, SessionWriter)> {
        let place = Some(place);
        self.type_in(&match of {
            AgentOf::Task { project, task } => Request::Attach {
                project,
                task,
                size,
                place,
            },
            AgentOf::Lead(of) => Request::AttachLead { of, size, place },
        })
    }

    /// The terminal of the session gets `size`. The connection is used up. A refusal of the daemon
    /// is the first message of the session.
    pub fn attach(
        self,
        project: ProjectName,
        id: TaskId,
        size: TerminalSize,
    ) -> anyhow::Result<(Subscription, SessionWriter)> {
        self.type_in(&Request::Attach {
            project,
            task: id,
            size,
            place: None,
        })
    }

    /// The terminal gets `size`. The connection is used up, and the sign-in is cancelled when it is
    /// closed. A refusal of the daemon is the first message.
    pub fn sign_in(
        self,
        kind: Kind,
        name: AccountName,
        size: TerminalSize,
    ) -> anyhow::Result<(Subscription, SessionWriter)> {
        self.type_in(&Request::AddAccount { kind, name, size })
    }

    pub fn accounts(&mut self, request: &Request) -> anyhow::Result<AccountList> {
        match self.request(request)? {
            Response::Accounts(accounts) => Ok(accounts),
            other => Err(unexpected(other)),
        }
    }

    fn type_in(self, request: &Request) -> anyhow::Result<(Subscription, SessionWriter)> {
        let stream = self.second_handle()?;
        let session = self.follow(request)?;
        Ok((session, SessionWriter::new(stream)))
    }

    fn follow(mut self, request: &Request) -> anyhow::Result<Subscription> {
        send(self.reader.get_mut(), request).context("could not talk to the daemon")?;
        Ok(self.into_subscription())
    }

    fn into_subscription(self) -> Subscription {
        // An earlier request leaves a timeout. This fails only on a connection that the
        // daemon has closed, where nothing waits.
        let _ = self.reader.get_ref().set_read_timeout(None);
        Subscription {
            reader: self.reader,
            host: self.host,
            place: SessionPlace::default(),
        }
    }

    fn second_handle(&self) -> anyhow::Result<UnixStream> {
        let stream = self.reader.get_ref().try_clone();
        stream.context("could not talk to the daemon")
    }
}

#[derive(Debug)]
pub struct Following(UnixStream);

impl Following {
    /// The tasks of `project` come and then every event that is recorded, or, with `after`, only
    /// the events after that one. If it was followed already, it begins again.
    pub fn subscribe(&mut self, project: ProjectName, after: Option<u64>) -> io::Result<()> {
        send(&mut self.0, &Request::Subscribe { project, after })
    }

    pub fn unsubscribe(&mut self, project: ProjectName) -> io::Result<()> {
        send(&mut self.0, &Request::Unsubscribe { project })
    }
}

/// See [`nook_protocol::protocol`] for the order of the messages.
#[derive(Debug)]
pub struct Subscription {
    reader: BufReader<UnixStream>,
    host: Option<Host>,
    place: SessionPlace,
}

impl Subscription {
    /// In the output of a session, after the last message. It counts only after a
    /// [`Response::SessionFound`].
    #[must_use]
    pub fn place(&self) -> &SessionPlace {
        &self.place
    }

    #[expect(
        clippy::should_implement_trait,
        reason = "it can fail, and it is not an iterator"
    )]
    pub fn next(&mut self) -> io::Result<Response> {
        let (message, length) = receive(&mut self.reader)?;
        match &message {
            Response::SessionFound { place, .. } => self.place = place.clone(),
            Response::SessionResized(_) | Response::SessionOutput(_) => self.place.at += length,
            _ => {}
        }
        Ok(for_machine(self.host.as_ref(), message))
    }

    /// If more has arrived already, it is too early to draw a session.
    #[must_use]
    pub fn has_more(&self) -> bool {
        !self.reader.buffer().is_empty()
    }
}

/// The daemon stops reading while the agent does not take its input, so a thread of its own writes
/// to the connection, and no method waits for the agent.
#[derive(Debug)]
pub struct SessionWriter {
    stream: Arc<UnixStream>,
    queue: mpsc::Sender<Outgoing>,
}

#[derive(Debug)]
enum Outgoing {
    Line(Vec<u8>),
    Flush(mpsc::Sender<()>),
}

impl SessionWriter {
    /// In bytes, so that one message stays below the limit of a line.
    const MAX_INPUT: usize = 64 * 1024;

    /// How long [`SessionWriter::detach`] waits for the daemon to take the input.
    const LAST_INPUT: Duration = Duration::from_secs(1);

    fn new(stream: UnixStream) -> Self {
        let stream = Arc::new(stream);
        let (queue, outgoing) = mpsc::channel();
        let target = Arc::clone(&stream);
        thread::spawn(move || {
            for next in outgoing {
                match next {
                    Outgoing::Line(line) => {
                        if (&*target).write_all(&line).is_err() {
                            break;
                        }
                    }
                    // Nobody may wait for it anymore.
                    Outgoing::Flush(done) => drop(done.send(())),
                }
            }
        });
        Self { stream, queue }
    }

    pub fn input(&self, bytes: &[u8]) -> io::Result<()> {
        bytes.chunks(Self::MAX_INPUT).try_for_each(|bytes| {
            self.send(&SessionInput::Input {
                bytes: bytes.to_vec(),
            })
        })
    }

    /// A pasted text, and an enter after it, see [`SessionInput::Submit`].
    pub fn submit(&self, text: &[u8]) -> io::Result<()> {
        let last = text.chunks(Self::MAX_INPUT).next_back().unwrap_or_default();
        self.input(&text[..text.len() - last.len()])?;
        self.send(&SessionInput::Submit {
            bytes: last.to_vec(),
        })
    }

    pub fn resize(&self, size: TerminalSize) -> io::Result<()> {
        self.send(&SessionInput::Resize(size))
    }

    /// The agent goes on and still gets what was typed, unless so much input is waiting that the
    /// daemon does not take the rest soon.
    pub fn detach(&self) {
        // It fails only if the connection has ended already, or on the timeout.
        let _ = self.written().recv_timeout(Self::LAST_INPUT);
        let _ = self.stream.shutdown(Shutdown::Both);
    }

    /// Tells once all input before this was written to the connection. It is disconnected instead
    /// if the connection has ended.
    #[must_use]
    pub fn written(&self) -> mpsc::Receiver<()> {
        let (done, written) = mpsc::channel();
        // Without the other thread, `done` is dropped here.
        let _ = self.queue.send(Outgoing::Flush(done));
        written
    }

    fn send(&self, input: &SessionInput) -> io::Result<()> {
        let mut line = serde_json::to_vec(input).map_err(io::Error::other)?;
        line.push(b'\n');
        self.queue
            .send(Outgoing::Line(line))
            .map_err(|_| io::ErrorKind::BrokenPipe.into())
    }
}

#[derive(Debug)]
pub enum Attempt {
    /// A daemon of this protocol version answered the handshake.
    Ready(Connection),
    /// Nothing listens: the socket file is missing, or it is a leftover of a
    /// daemon that died.
    NotRunning,
    /// The daemon went away during the handshake.
    Stopping,
    /// A daemon of another protocol version answered. An older one with no active
    /// task stops after it answers.
    OtherVersion {
        daemon_protocol: u32,
        active_tasks: u32,
    },
}

fn exchange(reader: &mut BufReader<UnixStream>, request: &Request) -> io::Result<Response> {
    send(reader.get_mut(), request)?;
    receive(reader).map(|(message, _)| message)
}

fn send(stream: &mut UnixStream, request: &Request) -> io::Result<()> {
    let mut line = serde_json::to_vec(request).map_err(io::Error::other)?;
    line.push(b'\n');
    stream.write_all(&line)
}

/// With the length of its line.
fn receive(reader: &mut BufReader<UnixStream>) -> io::Result<(Response, u64)> {
    let mut line = Vec::new();
    reader.read_until(b'\n', &mut line)?;
    Ok((parse(&line)?, line.len() as u64))
}

fn parse(line: &[u8]) -> io::Result<Response> {
    // A daemon that ends while it writes leaves a part of a line, which is no answer.
    if !line.ends_with(b"\n") {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    serde_json::from_slice(line).map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
}

fn for_machine(host: Option<&Host>, response: Response) -> Response {
    match host {
        Some(host) => host.commands_of(response),
        None => response,
    }
}

/// The request is not sent again, because the daemon may have done it.
fn no_answer(host: Option<&Host>, is_carried: bool, error: &io::Error) -> String {
    let what = if has_hung_up(error) {
        match host {
            // From here, a daemon that stopped looks like a network that did.
            Some(host) => format!("the connection to {host} ended before the answer came"),
            None if is_carried => "the connection ended before the answer came".to_owned(),
            None => "the daemon stopped before it answered".to_owned(),
        }
    } else if is_late(error) {
        match host {
            Some(host) => format!("the daemon on {host} does not answer"),
            None => "the daemon does not answer".to_owned(),
        }
    } else {
        return "could not talk to the daemon".to_owned();
    };
    format!("{what}; check what was done, and try again")
}

fn has_hung_up(error: &io::Error) -> bool {
    // What macOS answers when a timeout is set on a connection that was closed.
    let refused_a_timeout = Errno::from_io_error(error) == Some(Errno::INVAL);
    refused_a_timeout
        || matches!(
            error.kind(),
            io::ErrorKind::UnexpectedEof
                | io::ErrorKind::ConnectionReset
                | io::ErrorKind::BrokenPipe
                // What macOS can answer a moment after the daemon has closed.
                | io::ErrorKind::NotConnected
        )
}

fn is_late(error: &io::Error) -> bool {
    // It depends on the system which of the two it is.
    matches!(
        error.kind(),
        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
    )
}

/// This never starts a daemon.
pub fn attempt(daemon: impl Into<Address>) -> anyhow::Result<Attempt> {
    attempt_within(daemon, START_TIMEOUT)
}

/// The `limit` must not be zero.
pub fn attempt_within(daemon: impl Into<Address>, limit: Duration) -> anyhow::Result<Attempt> {
    let nook = match daemon.into() {
        Address::Local(nook) => nook,
        Address::Ssh(host) => return host.attempt(limit),
    };
    match connect_to(&nook)? {
        Some(stream) => handshake(stream, limit),
        None => Ok(Attempt::NotRunning),
    }
}

/// `None` if no daemon listens.
fn connect_to(nook: &NookDir) -> anyhow::Result<Option<UnixStream>> {
    let socket = nook.socket();
    match UnixStream::connect(&socket) {
        Ok(stream) => Ok(Some(stream)),
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
            ) =>
        {
            Ok(None)
        }
        Err(error) => {
            Err(error).with_context(|| format!("could not connect to {}", socket.display()))
        }
    }
}

/// What a daemon says to a hello with a version that none stops for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Probed {
    pub protocol: u32,
    pub active_tasks: u32,
}

/// Unlike [`attempt`], this never makes the daemon of another version stop. `None` if none runs.
pub fn probe(nook: &NookDir) -> anyhow::Result<Option<Probed>> {
    match connect_to(nook)? {
        Some(stream) => probe_over(&mut BufReader::new(stream), START_TIMEOUT),
        None => Ok(None),
    }
}

/// `None` if the daemon is stopping.
fn probe_over(
    reader: &mut BufReader<UnixStream>,
    limit: Duration,
) -> anyhow::Result<Option<Probed>> {
    const FAILED: &str = "the handshake with the daemon failed";
    let set = reader.get_ref().set_read_timeout(Some(limit));
    set.context(FAILED)?;
    match exchange(reader, &Request::Hello { protocol: 0 }) {
        Ok(Response::Error {
            code:
                ErrorCode::VersionMismatch {
                    daemon_protocol: protocol,
                    active_tasks,
                    ..
                },
            ..
        }) => Ok(Some(Probed {
            protocol,
            active_tasks,
        })),
        Ok(other) => Err(anyhow!("the daemon answered the handshake with {other:?}")),
        Err(error) if has_hung_up(&error) => Ok(None),
        Err(error) => Err(error).context(FAILED),
    }
}

/// For a client that has a way of its own to the daemon, such as an app that is updated apart from
/// it. Unlike [`attempt_within`], this never makes a daemon stop: the first hello has a version that
/// no daemon stops for, and the real one follows only if the versions are the same.
///
/// The `limit` is for each of the two answers and must not be zero.
pub fn attempt_over(stream: UnixStream, limit: Duration) -> anyhow::Result<Attempt> {
    let mut reader = BufReader::new(stream);
    let Some(probed) = probe_over(&mut reader, limit)? else {
        return Ok(Attempt::Stopping);
    };
    if probed.protocol != PROTOCOL_VERSION {
        return Ok(Attempt::OtherVersion {
            daemon_protocol: probed.protocol,
            active_tasks: probed.active_tasks,
        });
    }
    Ok(match handshake(reader.into_inner(), limit)? {
        Attempt::Ready(connection) => Attempt::Ready(Connection {
            is_carried: true,
            ..connection
        }),
        other => other,
    })
}

/// A connection that is welcome has no timeout afterwards.
fn say_hello(reader: &mut BufReader<UnixStream>, limit: Duration) -> io::Result<Response> {
    reader.get_ref().set_read_timeout(Some(limit))?;
    let hello = Request::Hello {
        protocol: PROTOCOL_VERSION,
    };
    let response = exchange(reader, &hello)?;
    // After any other answer, the daemon may have closed the connection already,
    // and the answer still counts.
    if matches!(response, Response::Welcome { .. }) {
        reader.get_ref().set_read_timeout(None)?;
    }
    Ok(response)
}

fn handshake(stream: UnixStream, limit: Duration) -> anyhow::Result<Attempt> {
    let mut reader = BufReader::new(stream);
    let response = match say_hello(&mut reader, limit) {
        Ok(response) => response,
        // A daemon that stops while it accepts us closes the connection
        // without an answer, or right after it.
        Err(error) if has_hung_up(&error) => return Ok(Attempt::Stopping),
        Err(error) => return Err(error).context("the handshake with the daemon failed"),
    };
    match response {
        Response::Welcome { protocol, version } => Ok(Attempt::Ready(Connection {
            reader,
            host: None,
            is_carried: false,
            protocol,
            version,
        })),
        Response::Error {
            code:
                ErrorCode::VersionMismatch {
                    daemon_protocol,
                    active_tasks,
                    ..
                },
            ..
        } => Ok(Attempt::OtherVersion {
            daemon_protocol,
            active_tasks,
        }),
        other => Err(anyhow!("the daemon answered the handshake with {other:?}")),
    }
}

/// The daemon moves to a session of its own, so Ctrl-C in the user's terminal does not reach it,
/// and neither it nor anything it starts can use that terminal. It outlives this process, and also
/// the directory for temporary files that this one may have, such as that of a task whose agent
/// runs `nook`. So it uses that of the system.
pub fn spawn_daemon(program: &Path) -> anyhow::Result<Child> {
    Command::new(program)
        // Not the leader of a process group, which could not start a session.
        .args(["daemon", "run", "--new-session"])
        .env_remove("TMPDIR")
        .current_dir("/")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .context("could not start the daemon")
}

fn stderr_of(child: &mut Child) -> String {
    let mut stderr = String::new();
    if let Some(mut pipe) = child.stderr.take() {
        // Whatever cannot be read is left out of the message.
        let _ = pipe.read_to_string(&mut stderr);
    }
    stderr.trim().to_owned()
}

/// Connects to the daemon of this protocol version, starting one if none is running.
///
/// This never removes a socket file with no listener: the daemon does while it holds the lock,
/// which is race-free. When two commands start a daemon at once, the lock lets one win, and the
/// other starter exits with code 3. A daemon that somebody stops before it answers exits with code
/// 0, and is started again.
///
/// A daemon of an older protocol version with no active task stops on its own after it answers, and
/// this function starts a new one. One with active tasks is left alone, and so is one of a newer
/// version.
pub fn connect(daemon: impl Into<Address>) -> anyhow::Result<Connection> {
    let nook = match daemon.into() {
        Address::Local(nook) => nook,
        Address::Ssh(host) => return host.connect(),
    };
    connect_within(&nook, START_TIMEOUT)
}

/// The `limit` is for the start of the daemon and for its answer.
fn connect_within(nook: &NookDir, limit: Duration) -> anyhow::Result<Connection> {
    let deadline = Instant::now() + limit;
    let mut starter: Option<Child> = None;
    loop {
        let attempt = match attempt_within(nook, limit) {
            // Its socket is open before it has started what waits, and only then it answers.
            Err(error) if error.downcast_ref().is_some_and(is_late) => {
                bail!(no_daemon_yet(nook, ""))
            }
            attempt => attempt?,
        };
        match attempt {
            Attempt::Ready(connection) => return Ok(connection),
            Attempt::OtherVersion {
                daemon_protocol, ..
            } if daemon_protocol > PROTOCOL_VERSION => bail!(
                "the daemon of a newer nook is running: it speaks protocol {daemon_protocol}, \
                 and this nook speaks protocol {PROTOCOL_VERSION}. Use the newer nook. To go \
                 back to this one, run `nook daemon stop`, which stops active tasks, then try \
                 again."
            ),
            Attempt::OtherVersion {
                daemon_protocol,
                active_tasks,
            } if active_tasks > 0 => bail!(
                "the running daemon speaks protocol {daemon_protocol}, but this nook speaks \
                 protocol {PROTOCOL_VERSION}, and the daemon has {active_tasks} active \
                 task(s) or lead(s). Run `nook daemon stop` after they finish, or \
                 before that to stop them, then try again."
            ),
            Attempt::OtherVersion { .. } | Attempt::Stopping => {}
            Attempt::NotRunning => match &mut starter {
                None => {
                    let program = std::env::current_exe();
                    let program = program.context("could not find the nook executable")?;
                    starter = Some(spawn_daemon(&program)?);
                }
                Some(child) => match child.try_wait()? {
                    None => {}
                    Some(status) if is_to_start_again(status) => starter = None,
                    Some(status) => bail!(
                        "could not start the daemon ({status}): {}",
                        stderr_of(child)
                    ),
                },
            },
        }
        if Instant::now() >= deadline {
            let mut reason = String::new();
            if let Some(child) = &mut starter
                && child.try_wait()?.is_some()
            {
                reason = format!(": {}", stderr_of(child));
            }
            bail!(no_daemon_yet(nook, &reason));
        }
        sleep(POLL_INTERVAL);
    }
}

/// The daemon that exited with `status` was stopped before it answered, or found another one.
fn is_to_start_again(status: ExitStatus) -> bool {
    status.success() || status.code() == Some(EXIT_ALREADY_RUNNING.into())
}

/// A daemon that holds the lock is healthy, but it can have much to do before it opens its socket,
/// such as after a crash, and one that stops can wait for its tasks. `reason` is what the daemon
/// that this process started has said if it has ended.
fn no_daemon_yet(nook: &NookDir, reason: &str) -> String {
    let seconds = START_TIMEOUT.as_secs();
    if let Ok(LockHolder::Daemon(_)) = LockHolder::find(nook) {
        return format!(
            "the daemon runs, but it did not answer within {seconds} seconds. It can still be \
             starting or stopping. Try again in a moment. If that does not help, see {}",
            nook.daemon_log().display()
        );
    }
    format!(
        "the daemon did not answer on {} within {seconds} seconds{reason}",
        nook.socket().display()
    )
}

/// Waits until the daemon has released its lock, which it does after it has stopped its tasks.
/// Returns whether a daemon ran.
///
/// It sends `SIGTERM` instead of a request, so it also stops a daemon of another protocol version,
/// and one that has not opened its socket yet.
pub fn stop_daemon(nook: &NookDir) -> anyhow::Result<bool> {
    let deadline = Instant::now() + STOP_TIMEOUT;
    let mut found = false;
    let mut signaled: Option<Pid> = None;
    loop {
        let holder = LockHolder::find(nook)?;
        if has_released(holder, signaled) {
            return Ok(found);
        }
        if let (LockHolder::Daemon(Some(pid)), None) = (holder, signaled) {
            match kill_process(pid, Signal::TERM) {
                Ok(()) => signaled = Some(pid),
                // It has exited since the lock was read.
                Err(Errno::SRCH) => {}
                Err(error) => {
                    return Err(error)
                        .with_context(|| format!("could not stop the daemon (process {pid})"));
                }
            }
        }
        found = true;
        if Instant::now() >= deadline {
            bail!(
                "the daemon did not stop within {} seconds; see {}",
                STOP_TIMEOUT.as_secs(),
                nook.daemon_log().display()
            );
        }
        sleep(POLL_INTERVAL);
    }
}

/// Whether the daemon that was `signaled`, if any, is not the `holder` of the lock anymore.
fn has_released(holder: LockHolder, signaled: Option<Pid>) -> bool {
    match (holder, signaled) {
        (LockHolder::Nobody, _) => true,
        // Another command has already started the next daemon.
        (LockHolder::Daemon(Some(pid)), Some(stopped)) => pid != stopped,
        (LockHolder::Daemon(_), _) => false,
    }
}

#[cfg(test)]
mod tests;
