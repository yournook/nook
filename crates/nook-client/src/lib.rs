//! The client side of the daemon protocol: connect to the daemon, starting it
//! first when none runs, and follow a project.
//!
//! The functions block. A client needs no async runtime to talk to the daemon.

pub mod clock;
mod hint;
mod patience;
mod refusal;
pub mod ssh;
mod task_text;
mod tell;
pub mod text;
pub mod trial;

use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, mpsc};
use std::thread::{self, sleep};
use std::time::{Duration, Instant};

use anyhow::{Context, anyhow, bail};
use nook_core::account::{AccountList, AccountName};
use nook_core::config::Kind;
use nook_core::daemon::LockHolder;
use nook_core::paths::NookDir;
use nook_core::project::ProjectName;
use nook_core::protocol::{
    ErrorCode, ListedProject, PROTOCOL_VERSION, ProjectKey, ProjectList, Request, Response,
    SessionInput,
};
use nook_core::status::{TaskDetails, TaskReport};
use nook_core::task::TaskId;
use nook_core::terminal::TerminalSize;
use rustix::io::Errno;
use rustix::process::{Pid, Signal, kill_process};

pub use patience::NotWanted;
use patience::Patience;
pub use refusal::{Refusal, unexpected};
pub use ssh::Address;
use ssh::Host;
pub use task_text::TextReader;
pub use tell::tell_projects_changed;

/// The exit code of `nook daemon run` when another daemon holds the lock.
pub const EXIT_ALREADY_RUNNING: u8 = 3;

/// How long [`connect`] waits for a daemon to come up, and how long a
/// handshake may take. The daemon shares it out among what it waits for.
pub use nook_core::daemon::START_TIMEOUT;

/// How long [`stop_daemon`] waits. A daemon may first have to finish starting,
/// and each step that ends process groups gives them several seconds.
const STOP_TIMEOUT: Duration = Duration::from_secs(60);

/// How often [`connect`] tries the socket, and [`stop_daemon`] the lock, while
/// they wait.
const POLL_INTERVAL: Duration = Duration::from_millis(20);

/// A connection to a daemon that has done its handshake.
#[derive(Debug)]
pub struct Connection {
    reader: BufReader<UnixStream>,
    /// The machine of the daemon, if it is another one.
    host: Option<Host>,
    /// The protocol version the daemon speaks.
    pub protocol: u32,
    /// The version of nook the daemon runs.
    pub version: String,
}

impl Connection {
    /// Sends `request` and returns the daemon's response.
    ///
    /// # Errors
    ///
    /// Returns an error if the connection fails or the daemon answers with
    /// something that is not a response.
    pub fn request(&mut self, request: &Request) -> anyhow::Result<Response> {
        self.request_while(request, || true)
    }

    /// Does what [`Connection::request`] does, and gives up as soon as `goes_on` says no. The
    /// connection is of no use after that.
    pub(crate) fn request_while(
        &mut self,
        request: &Request,
        goes_on: impl FnMut() -> bool,
    ) -> anyhow::Result<Response> {
        let answer = Patience::for_answer(request).exchange(&mut self.reader, request, goes_on);
        let answer = answer.map_err(|error| {
            let what = no_answer(self.host.as_ref(), &error);
            anyhow::Error::new(error).context(what)
        })?;
        Ok(for_machine(self.host.as_ref(), answer))
    }

    /// Sends a request that is answered with a task, and returns that task.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Connection::request`] and the error that the
    /// daemon answers with.
    pub fn request_task(&mut self, request: &Request) -> anyhow::Result<TaskReport> {
        match self.request(request)? {
            Response::Task(task) => Ok(task),
            other => Err(unexpected(other)),
        }
    }

    /// Returns the details of the task `id` of `project`.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Connection::request`] and the error that the
    /// daemon answers with.
    pub fn task_details(
        &mut self,
        project: ProjectName,
        id: TaskId,
    ) -> anyhow::Result<TaskDetails> {
        match self.request(&Request::ShowTask { project, task: id })? {
            Response::TaskDetails(details) => Ok(*details),
            other => Err(unexpected(other)),
        }
    }

    /// Returns the registered project that `key` names.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Connection::request`] and the error that the
    /// daemon answers with.
    pub fn find_project(&mut self, key: ProjectKey) -> anyhow::Result<ListedProject> {
        match self.request(&Request::FindProject { key })? {
            Response::Project(project) => Ok(project),
            other => Err(unexpected(other)),
        }
    }

    /// Returns the registered projects, and what `dir` is.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Connection::request`] and the error that the
    /// daemon answers with.
    pub fn projects(&mut self, dir: Option<PathBuf>) -> anyhow::Result<ProjectList> {
        match self.request(&Request::ListProjects { dir })? {
            Response::Projects(projects) => Ok(projects),
            other => Err(unexpected(other)),
        }
    }

    /// Follows `project`: asks for its tasks and then for every event that is
    /// recorded. The connection is used up.
    ///
    /// # Errors
    ///
    /// Returns an error if the request cannot be sent. A refusal of the daemon
    /// is the first message of the subscription.
    pub fn subscribe(self, project: ProjectName) -> anyhow::Result<Subscription> {
        self.follow(&Request::Subscribe {
            project,
            after: None,
        })
    }

    /// Follows how much of the plan of an agent is used. The connection is used up.
    ///
    /// # Errors
    ///
    /// Returns an error if the request cannot be sent.
    pub fn watch_usage(self) -> anyhow::Result<Subscription> {
        self.follow(&Request::WatchUsage)
    }

    /// Follows the registered projects and their groups. The connection is used up.
    ///
    /// # Errors
    ///
    /// Returns an error if the request cannot be sent.
    pub fn watch_projects(self) -> anyhow::Result<Subscription> {
        self.follow(&Request::WatchProjects)
    }

    /// Attaches to the session of the interactive task `id` of `project`, whose
    /// terminal gets `size`. The connection is used up.
    ///
    /// # Errors
    ///
    /// Returns an error if the request cannot be sent. A refusal of the daemon is
    /// the first message of the session.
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
        })
    }

    /// Makes the account `name` for the agents of `kind`, and signs in to it on a terminal that
    /// gets `size`. The connection is used up, and the sign-in is cancelled when it is closed.
    ///
    /// # Errors
    ///
    /// Returns an error if the request cannot be sent. A refusal of the daemon is the first
    /// message.
    pub fn sign_in(
        self,
        kind: Kind,
        name: AccountName,
        size: TerminalSize,
    ) -> anyhow::Result<(Subscription, SessionWriter)> {
        self.type_in(&Request::AddAccount { kind, name, size })
    }

    /// Sends a request about the accounts of the agents, and returns those that are there then.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Connection::request`] and the error that the daemon answers with.
    pub fn accounts(&mut self, request: &Request) -> anyhow::Result<AccountList> {
        match self.request(request)? {
            Response::Accounts(accounts) => Ok(accounts),
            other => Err(unexpected(other)),
        }
    }

    /// Sends `request`, which is answered with a terminal in which the client can type.
    fn type_in(self, request: &Request) -> anyhow::Result<(Subscription, SessionWriter)> {
        let stream =
            { self.reader.get_ref().try_clone() }.context("could not talk to the daemon")?;
        let session = self.follow(request)?;
        Ok((session, SessionWriter::new(stream)))
    }

    /// Runs the setup and the gates once for the project whose working tree contains `dir`.
    /// The user must have agreed to that. The connection is used up, and the trial stops
    /// when both parts of what is returned are dropped.
    ///
    /// # Errors
    ///
    /// Returns an error if the request cannot be sent. A refusal of the daemon is the
    /// first message.
    pub fn try_gates(self, dir: PathBuf) -> anyhow::Result<(Subscription, TrialStopper)> {
        let stream =
            { self.reader.get_ref().try_clone() }.context("could not talk to the daemon")?;
        let trial = self.follow(&Request::TryGates { dir })?;
        Ok((trial, TrialStopper(stream)))
    }

    /// Sends `request`, whose answer is every message that the daemon sends from then on.
    fn follow(mut self, request: &Request) -> anyhow::Result<Subscription> {
        // An earlier request leaves a timeout. This fails only on a connection that the
        // daemon has closed, where nothing waits.
        let _ = self.reader.get_ref().set_read_timeout(None);
        send(&mut self.reader, request).context("could not talk to the daemon")?;
        Ok(Subscription {
            reader: self.reader,
            host: self.host,
        })
    }
}

/// Stops the trial that [`Connection::try_gates`] started.
#[derive(Debug)]
pub struct TrialStopper(UnixStream);

impl TrialStopper {
    /// Asks the daemon to stop the trial. The last message comes when its processes and its
    /// worktree are gone.
    pub fn stop(&self) {
        // Fails only if the connection has ended, and the trial with it.
        let _ = self.0.shutdown(Shutdown::Write);
    }
}

/// The messages of a project, about the usage, of a session, or of a trial, that a client
/// follows. See [`nook_core::protocol`] for their order.
#[derive(Debug)]
pub struct Subscription {
    reader: BufReader<UnixStream>,
    /// The machine of the daemon, if it is another one.
    host: Option<Host>,
}

impl Subscription {
    /// Waits for the next message.
    ///
    /// # Errors
    ///
    /// Returns an error if the connection ends, also by [`SessionWriter::detach`],
    /// or if the daemon sends something that is not a response. A subscription that
    /// failed once is lost.
    #[expect(
        clippy::should_implement_trait,
        reason = "it can fail, and it is not an iterator"
    )]
    pub fn next(&mut self) -> io::Result<Response> {
        let message = receive(&mut self.reader)?;
        Ok(for_machine(self.host.as_ref(), message))
    }

    /// Whether more has arrived already, so that it is too early to draw a session.
    #[must_use]
    pub fn has_more(&self) -> bool {
        !self.reader.buffer().is_empty()
    }
}

/// What a client that is attached to a session sends. Threads can share it.
///
/// The daemon stops reading while the agent does not take its input, so a thread of
/// its own writes to the connection, and no method waits for the agent.
#[derive(Debug)]
pub struct SessionWriter {
    stream: Arc<UnixStream>,
    queue: mpsc::Sender<Outgoing>,
}

/// What the thread of a [`SessionWriter`] deals with.
#[derive(Debug)]
enum Outgoing {
    Line(Vec<u8>),
    /// Answers once everything before it is written.
    Flush(mpsc::Sender<()>),
}

impl SessionWriter {
    /// The most bytes of input in one message, so that it stays below the limit of
    /// a line.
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

    /// Types `bytes` on the terminal.
    ///
    /// # Errors
    ///
    /// Returns an error if the connection has ended.
    pub fn input(&self, bytes: &[u8]) -> io::Result<()> {
        bytes.chunks(Self::MAX_INPUT).try_for_each(|bytes| {
            self.send(&SessionInput::Input {
                bytes: bytes.to_vec(),
            })
        })
    }

    /// Gives the terminal another size.
    ///
    /// # Errors
    ///
    /// Returns an error if the connection has ended.
    pub fn resize(&self, size: TerminalSize) -> io::Result<()> {
        self.send(&SessionInput::Resize(size))
    }

    /// Leaves the session. The agent goes on and still gets what was typed, unless
    /// so much input is waiting that the daemon does not take the rest soon.
    pub fn detach(&self) {
        let (done, flushed) = mpsc::channel();
        // Both fail only if the connection has ended already, or on the timeout.
        let _ = self.queue.send(Outgoing::Flush(done));
        let _ = flushed.recv_timeout(Self::LAST_INPUT);
        let _ = self.stream.shutdown(Shutdown::Both);
    }

    fn send(&self, input: &SessionInput) -> io::Result<()> {
        let mut line = serde_json::to_vec(input).map_err(io::Error::other)?;
        line.push(b'\n');
        self.queue
            .send(Outgoing::Line(line))
            .map_err(|_| io::ErrorKind::BrokenPipe.into())
    }
}

/// What one try at the socket found.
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
        /// The protocol version the daemon speaks.
        daemon_protocol: u32,
        /// How many tasks of the daemon are active.
        active_tasks: u32,
    },
}

/// Sends one request line and reads one response line.
fn exchange(reader: &mut BufReader<UnixStream>, request: &Request) -> io::Result<Response> {
    send(reader, request)?;
    receive(reader)
}

fn send(reader: &mut BufReader<UnixStream>, request: &Request) -> io::Result<()> {
    let mut line = serde_json::to_vec(request).map_err(io::Error::other)?;
    line.push(b'\n');
    reader.get_mut().write_all(&line)
}

fn receive(reader: &mut BufReader<UnixStream>) -> io::Result<Response> {
    let mut line = Vec::new();
    reader.read_until(b'\n', &mut line)?;
    parse(&line)
}

/// The response in `line`, which was read up to its end or that of the connection.
fn parse(line: &[u8]) -> io::Result<Response> {
    // A daemon that ends while it writes leaves a part of a line, which is no answer.
    if !line.ends_with(b"\n") {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    serde_json::from_slice(line).map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
}

/// `response` with its commands as the user calls them for the daemon on `host`.
fn for_machine(host: Option<&Host>, response: Response) -> Response {
    match host {
        Some(host) => host.commands_of(response),
        None => response,
    }
}

/// What is said if `error` came in place of an answer of the daemon on `host`. The request is
/// not sent again, because the daemon may have done it.
fn no_answer(host: Option<&Host>, error: &io::Error) -> String {
    let what = if has_hung_up(error) {
        match host {
            // From here, a daemon that stopped looks like a network that did.
            Some(host) => format!("the connection to {host} ended before the answer came"),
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

/// Whether `error` says that the daemon has closed the connection.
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

/// Whether `error` says that nothing came in time.
fn is_late(error: &io::Error) -> bool {
    // It depends on the system which of the two it is.
    matches!(
        error.kind(),
        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
    )
}

/// Connects to the daemon and does the handshake once. It never starts a
/// daemon.
///
/// # Errors
///
/// Returns an error if the socket cannot be used for another reason than that
/// nothing listens, if the other machine cannot be reached, or if the handshake
/// fails otherwise.
pub fn attempt(daemon: impl Into<Address>) -> anyhow::Result<Attempt> {
    attempt_within(daemon, START_TIMEOUT)
}

/// Does what [`attempt`] does, but waits only for `limit` until the daemon answers. The
/// limit must not be zero.
///
/// # Errors
///
/// Returns the errors of [`attempt`].
pub fn attempt_within(daemon: impl Into<Address>, limit: Duration) -> anyhow::Result<Attempt> {
    let nook = match daemon.into() {
        Address::Local(nook) => nook,
        Address::Ssh(host) => return host.attempt(limit),
    };
    let socket = nook.socket();
    let stream = match UnixStream::connect(&socket) {
        Ok(stream) => stream,
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
            ) =>
        {
            return Ok(Attempt::NotRunning);
        }
        Err(error) => {
            return Err(error)
                .with_context(|| format!("could not connect to {}", socket.display()));
        }
    };
    handshake(stream, limit)
}

/// Sends the hello and returns the answer, for which it waits only for `limit`. A
/// connection that is welcome has no timeout afterwards.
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

/// Does the handshake on `stream`, which is connected to a daemon.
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

/// Starts `nook daemon run` of the nook `program` in the background. It moves to a
/// session of its own, so Ctrl-C in the user's terminal does not reach it, and neither
/// it nor anything it starts can use that terminal. It outlives this process, and also the
/// directory for temporary files that this one may have, such as that of a task whose agent
/// runs `nook`. So it uses that of the system.
///
/// # Errors
///
/// Returns an error if `program` cannot be started.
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

/// Reads what an exited starter wrote to its standard error.
fn stderr_of(child: &mut Child) -> String {
    let mut stderr = String::new();
    if let Some(mut pipe) = child.stderr.take() {
        // Whatever cannot be read is left out of the message.
        let _ = pipe.read_to_string(&mut stderr);
    }
    stderr.trim().to_owned()
}

/// Connects to the daemon of this protocol version, starting one if none is
/// running.
///
/// A socket file with no listener, which a crash or a reboot leaves behind,
/// counts as no daemon. This function never removes the file: the daemon
/// removes a stale socket while it holds the lock, which is race-free. When
/// two commands start a daemon at once, the lock lets one win, and the other
/// starter exits with code 3. The loop then finds the winner's socket. A daemon
/// that somebody stops before it answers exits with code 0, and is started again.
///
/// A daemon of an older protocol version with no active task stops on its own
/// after it answers, and this function starts a new one. One with active tasks
/// is left alone, and so is one of a newer version.
///
/// On another machine, the nook there starts the daemon.
///
/// # Errors
///
/// Returns an error if a daemon of a newer protocol version runs, if one of an
/// older version has active tasks,
/// if the daemon cannot be started, or if none answers within ten seconds.
pub fn connect(daemon: impl Into<Address>) -> anyhow::Result<Connection> {
    let nook = match daemon.into() {
        Address::Local(nook) => nook,
        Address::Ssh(host) => return host.connect(),
    };
    connect_within(&nook, START_TIMEOUT)
}

/// Does what [`connect`] says for the daemon of `nook`, with `limit` for its start and for its answer.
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
                 task(s). Run `nook daemon stop` after they finish, then try again."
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
                    Some(status)
                        if status.success()
                            || status.code() == Some(i32::from(EXIT_ALREADY_RUNNING)) =>
                    {
                        starter = None;
                    }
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

/// What [`connect`] says when its time is over. A daemon that holds the lock is healthy, but it can
/// have much to do before it opens its socket, such as after a crash, and one that stops can wait
/// for its tasks. `reason` is what the daemon that this process started has said if it has ended.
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

/// Stops the daemon of `nook` and waits until it has released its lock, which
/// it does after it has stopped its tasks. Returns whether a daemon ran.
///
/// It sends `SIGTERM` instead of a request, so it also stops a daemon of
/// another protocol version, and one that has not opened its socket yet.
///
/// # Errors
///
/// Returns an error if the lock cannot be read, if the daemon cannot be
/// signaled, or if it still runs after a minute.
pub fn stop_daemon(nook: &NookDir) -> anyhow::Result<bool> {
    let deadline = Instant::now() + STOP_TIMEOUT;
    let mut found = false;
    let mut signaled: Option<Pid> = None;
    loop {
        match (LockHolder::find(nook)?, signaled) {
            (LockHolder::Nobody, _) => return Ok(found),
            // Another command has already started the next daemon.
            (LockHolder::Daemon(Some(pid)), Some(stopped)) if pid != stopped => return Ok(true),
            (LockHolder::Daemon(Some(pid)), None) => match kill_process(pid, Signal::TERM) {
                Ok(()) => signaled = Some(pid),
                // It has exited since the lock was read.
                Err(Errno::SRCH) => {}
                Err(error) => {
                    return Err(error)
                        .with_context(|| format!("could not stop the daemon (process {pid})"));
                }
            },
            (LockHolder::Daemon(_), _) => {}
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn half_a_line_is_a_lost_connection_and_not_an_answer() {
        for sent in ["", r#"{"type":"po"#, r#"{"type":"pong"}"#] {
            let build = Host::new("build", &NookDir::new("/home/me/.nook")).unwrap();
            for (host, expected) in [
                (None, "the daemon stopped before"),
                (Some(build), "the connection to build ended before"),
            ] {
                let (client, mut daemon) =
                    UnixStream::pair().expect("a pair of sockets should open");
                daemon.write_all(sent.as_bytes()).unwrap();
                daemon.shutdown(Shutdown::Write).unwrap();
                let mut connection = Connection {
                    reader: BufReader::new(client),
                    host,
                    protocol: 0,
                    version: String::new(),
                };

                let error = connection.request(&Request::Ping).unwrap_err();

                let said = error.to_string();
                assert!(said.starts_with(expected), "{said}");
                assert!(!Refusal::is_reason_of(&error), "{sent:?}: {error:#}");
            }
        }
    }

    #[test]
    fn a_request_without_an_answer_says_whether_the_daemon_or_the_connection_is_gone() {
        let build = Host::new("build", &NookDir::new("/home/me/.nook")).unwrap();
        let check = "; check what was done, and try again";
        for (kind, here, there) in [
            (
                io::ErrorKind::UnexpectedEof,
                format!("the daemon stopped before it answered{check}"),
                format!("the connection to build ended before the answer came{check}"),
            ),
            (
                io::ErrorKind::TimedOut,
                format!("the daemon does not answer{check}"),
                format!("the daemon on build does not answer{check}"),
            ),
            (
                io::ErrorKind::InvalidData,
                "could not talk to the daemon".to_owned(),
                "could not talk to the daemon".to_owned(),
            ),
        ] {
            assert_eq!(no_answer(None, &kind.into()), here);
            assert_eq!(no_answer(Some(&build), &kind.into()), there);
        }
    }

    #[test]
    fn a_message_of_a_subscription_names_the_commands_for_the_other_machine() {
        let build = Host::new("build", &NookDir::new("/home/me/.nook")).unwrap();
        for (host, expected) in [
            (Some(build), "`nook --host build project start`"),
            (None, "`nook project start`"),
        ] {
            let (client, mut daemon) = UnixStream::pair().expect("a pair of sockets should open");
            let refusal = Response::error(ErrorCode::RequestFailed, "`nook project start`");
            let mut line = serde_json::to_vec(&refusal).unwrap();
            line.push(b'\n');
            daemon.write_all(&line).unwrap();
            let connection = Connection {
                reader: BufReader::new(client),
                host,
                protocol: 0,
                version: String::new(),
            };

            let mut subscription = connection.watch_usage().unwrap();

            let Response::Error { message, .. } = subscription.next().unwrap() else {
                panic!("it is the refusal");
            };
            assert_eq!(message, expected);
        }
    }

    /// The socket opens only once what an earlier daemon left is tidied up.
    #[test]
    fn a_daemon_that_is_not_ready_in_time_is_told_from_none() {
        let home = nook_test_support::TempHome::new();
        let nook = NookDir::new(home.nook_dir());
        nook.create().unwrap();
        let socket = nook.socket().display().to_string();
        let none = format!("the daemon did not answer on {socket} within 10 seconds: it failed");
        assert_eq!(no_daemon_yet(&nook, ": it failed"), none);

        let lock = nook_core::lock::ProjectLock::try_acquire(&nook.root().join("daemon.lock"));
        let _held = lock.unwrap().expect("nobody else has it");

        let log = nook.daemon_log().display().to_string();
        let starts = format!(
            "the daemon runs, but it did not answer within 10 seconds. It can still be starting or \
             stopping. Try again in a moment. If that does not help, see {log}"
        );
        assert_eq!(no_daemon_yet(&nook, ""), starts);

        // It opens its socket before it answers.
        let _socket = std::os::unix::net::UnixListener::bind(nook.socket()).unwrap();
        let error = connect_within(&nook, Duration::from_millis(1))
            .err()
            .unwrap();
        assert_eq!(error.to_string(), starts);
    }

    #[test]
    fn a_daemon_that_closed_before_the_timeout_is_set_is_stopping() {
        let (client, daemon) = UnixStream::pair().expect("a pair of sockets should open");
        drop(daemon);

        let attempt = handshake(client, START_TIMEOUT);
        let attempt = attempt.expect("a closed connection should be no error");

        assert!(matches!(attempt, Attempt::Stopping), "{attempt:?}");
    }

    #[test]
    fn a_socket_that_is_not_connected_anymore_was_closed_by_the_daemon() {
        for errno in [Errno::NOTCONN, Errno::CONNRESET, Errno::PIPE, Errno::INVAL] {
            assert!(has_hung_up(&errno.into()), "{errno}");
        }
        for errno in [Errno::ACCESS, Errno::AGAIN] {
            assert!(!has_hung_up(&errno.into()), "{errno}");
        }
    }

    #[test]
    fn a_handshake_waits_only_for_its_limit() {
        let (client, _daemon) = UnixStream::pair().expect("a pair of sockets should open");

        let error = handshake(client, Duration::from_millis(1)).unwrap_err();

        assert_eq!(error.to_string(), "the handshake with the daemon failed");
    }
}
