//! The client side of the daemon protocol: connect to the daemon, starting it
//! first when none runs, and follow a project.
//!
//! The functions block. A client needs no async runtime to talk to the daemon.

pub mod text;

use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::process::{Child, Command, Stdio};
use std::thread::sleep;
use std::time::{Duration, Instant};

use anyhow::{Context, anyhow, bail};
use nook_core::daemon::LockHolder;
use nook_core::paths::NookDir;
use nook_core::project::ProjectName;
use nook_core::protocol::{ErrorCode, PROTOCOL_VERSION, Request, Response};
use nook_core::status::{TaskDetails, TaskReport};
use nook_core::task::TaskId;
use rustix::io::Errno;
use rustix::process::{Pid, Signal, kill_process};

/// The exit code of `nook daemon run` when another daemon holds the lock.
pub const EXIT_ALREADY_RUNNING: u8 = 3;

/// How long [`connect`] waits for a daemon to come up, and how long a
/// handshake may take.
const START_TIMEOUT: Duration = Duration::from_secs(10);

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
        exchange(&mut self.reader, request).context("could not talk to the daemon")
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

    /// Returns every task of `project`, ordered by ID.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Connection::request`] and the error that the
    /// daemon answers with.
    pub fn tasks(&mut self, project: ProjectName) -> anyhow::Result<Vec<TaskReport>> {
        match self.request(&Request::ListTasks { project })? {
            Response::Tasks { tasks } => Ok(tasks),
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

    /// Follows `project`: asks for its tasks and then for every event that is
    /// recorded. The connection is used up.
    ///
    /// # Errors
    ///
    /// Returns an error if the request cannot be sent. A refusal of the daemon
    /// is the first message of the subscription.
    pub fn subscribe(mut self, project: ProjectName) -> anyhow::Result<Subscription> {
        send(
            &mut self.reader,
            &Request::Subscribe {
                project,
                after: None,
            },
        )
        .context("could not talk to the daemon")?;
        Ok(Subscription {
            reader: self.reader,
        })
    }

    /// Asks the daemon to interrupt the task `id` of `project`.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Connection::request`] and the error that the
    /// daemon answers with.
    pub fn interrupt(&mut self, project: ProjectName, id: TaskId) -> anyhow::Result<()> {
        match self.request(&Request::Interrupt { project, task: id })? {
            Response::InterruptRequested => Ok(()),
            other => Err(unexpected(other)),
        }
    }
}

/// The messages of a project that a client follows. See
/// [`nook_core::protocol`] for their order.
#[derive(Debug)]
pub struct Subscription {
    reader: BufReader<UnixStream>,
}

impl Subscription {
    /// Waits for the next message.
    ///
    /// # Errors
    ///
    /// Returns an error if the connection ends or the daemon sends something
    /// that is not a response. A subscription that failed once is lost.
    #[expect(
        clippy::should_implement_trait,
        reason = "it can fail, and it is not an iterator"
    )]
    pub fn next(&mut self) -> io::Result<Response> {
        receive(&mut self.reader)
    }
}

/// The error for a response that is not the answer to the request.
#[must_use]
pub fn unexpected(response: Response) -> anyhow::Error {
    match response {
        Response::Error { message, .. } => anyhow!(message),
        other => anyhow!("the daemon gave an unexpected answer: {other:?}"),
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
    /// A daemon of another protocol version answered. With no active task it
    /// stops after it answers.
    OtherVersion {
        /// The protocol version the daemon speaks.
        daemon_protocol: u32,
        /// How many tasks of the daemon are active. With none, the daemon
        /// stops, and with some it keeps running.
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
    if reader.read_until(b'\n', &mut line)? == 0 {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    serde_json::from_slice(&line).map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
}

/// Connects to the socket and does the handshake once. It never starts a
/// daemon.
///
/// # Errors
///
/// Returns an error if the socket cannot be used for another reason than that
/// nothing listens, or if the handshake fails otherwise.
pub fn attempt(nook: &NookDir) -> anyhow::Result<Attempt> {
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
    stream.set_read_timeout(Some(START_TIMEOUT))?;
    let mut reader = BufReader::new(stream);
    let hello = Request::Hello {
        protocol: PROTOCOL_VERSION,
    };
    let response = match exchange(&mut reader, &hello) {
        Ok(response) => response,
        // A daemon that stops while it accepts us closes the connection
        // without an answer.
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::UnexpectedEof
                    | io::ErrorKind::ConnectionReset
                    | io::ErrorKind::BrokenPipe
            ) =>
        {
            return Ok(Attempt::Stopping);
        }
        Err(error) => return Err(error).context("the handshake with the daemon failed"),
    };
    match response {
        Response::Welcome { protocol, version } => {
            reader.get_ref().set_read_timeout(None)?;
            Ok(Attempt::Ready(Connection {
                reader,
                protocol,
                version,
            }))
        }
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

/// Starts `nook daemon run` in the background. It moves to a session of its
/// own, so Ctrl-C in the user's terminal does not reach it, and neither it nor
/// anything it starts can use that terminal. It outlives this process.
fn spawn_daemon() -> anyhow::Result<Child> {
    let exe = std::env::current_exe().context("could not find the nook executable")?;
    Command::new(exe)
        // Not the leader of a process group, which could not start a session.
        .args(["daemon", "run", "--new-session"])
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
/// starter exits with code 3. The loop then finds the winner's socket.
///
/// A daemon of another protocol version with no active task stops on its own
/// after it answers, and this function starts a new one. One with active tasks
/// is left alone.
///
/// # Errors
///
/// Returns an error if a daemon of another protocol version has active tasks,
/// if the daemon cannot be started, or if none answers within ten seconds.
pub fn connect(nook: &NookDir) -> anyhow::Result<Connection> {
    let deadline = Instant::now() + START_TIMEOUT;
    let mut starter: Option<Child> = None;
    loop {
        match attempt(nook)? {
            Attempt::Ready(connection) => return Ok(connection),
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
                None => starter = Some(spawn_daemon()?),
                Some(child) => match child.try_wait()? {
                    None => {}
                    Some(status) if status.code() == Some(i32::from(EXIT_ALREADY_RUNNING)) => {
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
            bail!(
                "the daemon did not answer on {} within {} seconds{reason}",
                nook.socket().display(),
                START_TIMEOUT.as_secs()
            );
        }
        sleep(POLL_INTERVAL);
    }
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
