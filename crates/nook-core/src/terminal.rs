//! The pseudo-terminal of an interactive agent, and the clients attached to it.
//!
//! The daemon owns the terminal, so the agent goes on when a client leaves. What
//! the agent prints and every change of the size go to one recording, in order. A
//! client gets the recording from its start and then what is added to it, so it
//! can build the same screen as a client that was there all the time
//! (`docs/platform-behavior.md`, section 11).
//!
//! The recording is a file that only the run of the agent appends to. Each client
//! reads it at its own pace, so one that reads slowly delays nobody. It holds the
//! messages of [`crate::protocol`] as they are sent, and it has no name on the
//! disk, so nothing is left of it after the session or a crash.
//!
//! [`channel`] makes the two sides: [`Host`] for the run, and [`Terminal`] for the
//! clients. The session has ended when the host is dropped.

pub(crate) mod protocol;

use std::convert::Infallible;
use std::fs::{self, File};
use std::future::pending;
use std::io::{self, Write};
use std::num::NonZeroU16;
use std::os::fd::OwnedFd;
use std::os::unix::fs::FileExt;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use pty_process::{Pts, Pty};
use rustix::io::{Errno, fcntl_dupfd_cloexec};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::{mpsc, watch};
use tokio::time::timeout;

use crate::Error;
use crate::activity::{Session, Watch};
use crate::private;
use crate::protocol::{Response, SessionOutput};
use crate::spawn;
use crate::step::End;

/// The most bytes that are read from a terminal or a recording at once.
const CHUNK: usize = 16 * 1024;

/// How many messages with input may wait for the agent to read them. A client that
/// sends more waits.
const WAITING_INPUT: usize = 16;

/// The largest size of a recording, in bytes. It has to be whole to be of use, so
/// an agent that prints more is stopped, before it fills the disk.
const RECORDING_LIMIT: u64 = 1024 * 1024 * 1024;

/// How many chunks are read at most when nothing more is waited for. A terminal
/// holds less, but a process that left the session can go on printing.
const DRAINED_CHUNKS: usize = 64;

/// The size of a terminal in characters.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalSize {
    /// The number of rows.
    pub rows: NonZeroU16,
    /// The number of columns.
    pub cols: NonZeroU16,
}

impl TerminalSize {
    /// The usual size of a terminal, for one whose size is not known.
    pub const DEFAULT: Self = Self {
        rows: NonZeroU16::new(24).unwrap(),
        cols: NonZeroU16::new(80).unwrap(),
    };
}

impl From<TerminalSize> for pty_process::Size {
    fn from(size: TerminalSize) -> Self {
        Self::new(size.rows.get(), size.cols.get())
    }
}

/// The part of a recording that clients may read.
#[derive(Debug, Clone, Default)]
struct Recorded {
    /// `None` until the agent is about to start.
    file: Option<Arc<File>>,
    len: u64,
}

/// The side of the run that starts the agent.
#[derive(Debug)]
pub(crate) struct Host {
    size: watch::Receiver<TerminalSize>,
    input: mpsc::Receiver<Vec<u8>>,
    /// Set to true once the user is done.
    finished: watch::Receiver<bool>,
    recorded: watch::Sender<Recorded>,
    /// Learns what the agent and the user do.
    pub(crate) watch: Watch,
}

/// The side of the clients.
#[derive(Debug, Clone)]
pub(crate) struct Terminal {
    /// Tells what the task does.
    pub(crate) watch: Watch,
    keyboard: Keyboard,
    finished: watch::Sender<bool>,
    recorded: watch::Receiver<Recorded>,
}

/// What a client does to the terminal.
#[derive(Debug, Clone)]
pub(crate) struct Keyboard {
    size: watch::Sender<TerminalSize>,
    input: mpsc::Sender<Vec<u8>>,
}

/// Makes the two sides of a terminal that does not exist yet.
pub(crate) fn channel() -> (Host, Terminal) {
    let (size, wanted_size) = watch::channel(TerminalSize::DEFAULT);
    let (input, typed) = mpsc::channel(WAITING_INPUT);
    let (finish, finished) = watch::channel(false);
    let (recorded, recording) = watch::channel(Recorded::default());
    let watch = Watch::default();
    let host = Host {
        size: wanted_size,
        input: typed,
        finished,
        recorded,
        watch: watch.clone(),
    };
    let terminal = Terminal {
        watch,
        keyboard: Keyboard { size, input },
        finished: finish,
        recorded: recording,
    };
    (host, terminal)
}

impl Terminal {
    /// Attaches a client whose screen has `size`, which the terminal then gets.
    pub(crate) fn attach(&self, size: TerminalSize) -> Attachment {
        self.keyboard.resize(size);
        Attachment {
            keyboard: self.keyboard.clone(),
            recorded: self.recorded.clone(),
            sent: 0,
        }
    }

    /// Ends the session as the user wants it, without a failure of the agent.
    pub(crate) fn finish(&self) {
        self.finished.send_replace(true);
    }
}

impl Keyboard {
    /// Gives the terminal another size. The last client that does so decides.
    pub(crate) fn resize(&self, size: TerminalSize) {
        self.size
            .send_if_modified(|now| std::mem::replace(now, size) != size);
    }

    /// Passes `bytes` to the agent. Waits while too much input is waiting already.
    pub(crate) async fn send(&self, bytes: Vec<u8>) {
        // The session has ended if this fails, and nobody reads the input.
        let _ = self.input.send(bytes).await;
    }
}

/// One client of a session.
#[derive(Debug)]
pub struct Attachment {
    pub(crate) keyboard: Keyboard,
    recorded: watch::Receiver<Recorded>,
    /// How much of the recording the client has got.
    sent: u64,
}

impl Attachment {
    /// The next part of the recording, which is never empty, or `None` once the
    /// session has ended and all of it was returned. Waits until there is more.
    ///
    /// A part can end inside of a message, and the next one then goes on there.
    ///
    /// # Errors
    ///
    /// Returns an error if the recording cannot be read.
    pub(crate) async fn next(&mut self) -> io::Result<Option<Vec<u8>>> {
        loop {
            let Recorded { file, len } = self.recorded.borrow_and_update().clone();
            if let Some(file) = file
                && self.sent < len
            {
                let rest = usize::try_from(len - self.sent).unwrap_or(CHUNK);
                let mut part = vec![0; rest.min(CHUNK)];
                file.read_exact_at(&mut part, self.sent)?;
                self.sent += part.len() as u64;
                return Ok(Some(part));
            }
            // Fails only if nothing was recorded since it was looked at above.
            if self.recorded.changed().await.is_err() {
                return Ok(None);
            }
        }
    }
}

/// The file that holds the recording.
#[derive(Debug)]
struct Recording {
    file: Arc<File>,
    len: u64,
    limit: u64,
}

impl Recording {
    /// Creates an empty one in the directory `dir`.
    fn create(dir: &Path, limit: u64) -> Result<Self, Error> {
        let path = dir.join("agent.recording");
        let file = private::file()
            .truncate(true)
            .read(true)
            .write(true)
            .open(&path)
            .and_then(|file| fs::remove_file(&path).map(|()| file))
            .map_err(not_recorded)?;
        Ok(Self {
            file: Arc::new(file),
            len: 0,
            limit,
        })
    }

    /// Appends `message` and shows it to the clients.
    fn append(
        &mut self,
        message: &Response,
        clients: &watch::Sender<Recorded>,
    ) -> Result<(), Error> {
        let mut line = serde_json::to_vec(message)
            .map_err(io::Error::other)
            .map_err(not_recorded)?;
        line.push(b'\n');
        let len = self.len + line.len() as u64;
        if len > self.limit {
            return Err(Error::other(format!(
                "the agent printed more than the {} MiB that Nook records of a session",
                self.limit / (1024 * 1024)
            )));
        }
        (&*self.file).write_all(&line).map_err(not_recorded)?;
        self.len = len;
        clients.send_replace(Recorded {
            file: Some(Arc::clone(&self.file)),
            len,
        });
        Ok(())
    }
}

fn not_recorded(source: io::Error) -> Error {
    Error::failed("could not record the session", source)
}

/// What happened on a [`Screen`].
enum Activity {
    Output(io::Result<usize>),
    InputTaken(io::Result<usize>),
    Input(Vec<u8>),
    Resized,
}

impl Host {
    /// Starts the recording of an agent that is about to run, and opens its terminal
    /// with the size that the clients want. `logs` is the directory for the
    /// recording, and `log` gets the output as it is. The returned [`Pts`] is the end
    /// of the terminal for the agent.
    ///
    /// # Errors
    ///
    /// Fails if the recording cannot be written, or the terminal cannot be opened.
    pub(crate) fn open(&mut self, logs: &Path, log: File) -> Result<(Pts, Screen<'_>), Error> {
        let size = *self.size.borrow_and_update();
        let mut recording = Recording::create(logs, RECORDING_LIMIT)?;
        recording.append(&Response::SessionResized(size), &self.recorded)?;
        let not_opened = |source| Error::failed("could not open a terminal", source);
        let (pty, pts) = spawn::open_terminal(size).map_err(not_opened)?;
        let end_of_agent =
            fcntl_dupfd_cloexec(&pts, 0).map_err(|errno| not_opened(errno.into()))?;
        let screen = Screen {
            host: self,
            pty,
            _end_of_agent: end_of_agent,
            recording: Some(recording),
            log,
            input: Vec::new(),
            output_ended: false,
            buffer: vec![0; CHUNK],
        };
        Ok((pts, screen))
    }
}

/// The terminal of an agent that runs. Nothing moves on it unless one of the
/// methods is being awaited. They can be cancelled without losing anything.
pub(crate) struct Screen<'h> {
    host: &'h mut Host,
    pty: Pty,
    /// The end of the terminal that the agent has too. If the agent were the last to
    /// close it, macOS would throw away what is not read within less than a second, and
    /// a daemon that is held up can be later. As it is, the agent ends only once
    /// everything is read. It is after `pty`, so that it closes last: closing it can
    /// wait for unread output as long as `pty` is open.
    _end_of_agent: OwnedFd,
    /// `None` once it could not be written.
    recording: Option<Recording>,
    /// Gets the output as it is.
    log: File,
    /// What the agent has yet to take.
    input: Vec<u8>,
    output_ended: bool,
    buffer: Vec<u8>,
}

impl Screen<'_> {
    /// Passes output, input, and sizes on until the user has finished the session,
    /// also if it already was, or until none came for `limit`.
    ///
    /// # Errors
    ///
    /// Fails if the output cannot be recorded, or is more than Nook records.
    pub(crate) async fn until_over(&mut self, limit: Duration) -> Result<End, Error> {
        let mut finished = self.host.finished.clone();
        let finished = async move {
            if finished.wait_for(|&yes| yes).await.is_err() {
                // No client can finish it anymore.
                pending::<()>().await;
            }
        };
        let idle = async {
            while let Ok(step) = timeout(limit, self.step()).await {
                step?;
            }
            Ok(End::TimedOut)
        };
        tokio::select! {
            biased;
            () = finished => Ok(End::Finished),
            idle = idle => idle,
        }
    }

    /// Passes output, input, and sizes on without an end, also if the output
    /// cannot be recorded.
    pub(crate) async fn forever(&mut self) -> Infallible {
        loop {
            if let Err(error) = self.step().await {
                tracing::error!(%error, "could not record the end of a session");
            }
        }
    }

    /// Records what the agent printed last, without waiting for more, and closes
    /// the terminal.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Screen::until_over`].
    pub(crate) fn finish(mut self) -> Result<(), Error> {
        self.drain()
    }

    /// Waits until something happens and deals with it.
    async fn step(&mut self) -> Result<(), Error> {
        let activity = {
            let (mut output, mut input) = self.pty.split();
            tokio::select! {
                read = output.read(&mut self.buffer), if !self.output_ended => {
                    Activity::Output(read)
                }
                taken = input.write(&self.input), if !self.input.is_empty() => {
                    Activity::InputTaken(taken)
                }
                Some(bytes) = self.host.input.recv(), if self.input.is_empty() => {
                    Activity::Input(bytes)
                }
                Ok(()) = self.host.size.changed() => Activity::Resized,
                else => pending().await,
            }
        };
        match activity {
            Activity::Output(Ok(read @ 1..)) => self.record_output(read)?,
            // On macOS, the agent has ended. On Linux, `_end_of_agent` prevents this.
            Activity::Output(_) => self.output_ended = true,
            Activity::InputTaken(Ok(taken)) => drop(self.input.drain(..taken)),
            Activity::InputTaken(Err(error)) => {
                tracing::debug!(%error, "the agent does not take input");
                self.input.clear();
            }
            Activity::Input(bytes) => {
                let watch = &self.host.watch;
                watch.in_session(|session, now| session.typed(&bytes, now));
                self.input = bytes;
            }
            Activity::Resized => {
                let size = *self.host.size.borrow_and_update();
                self.host.watch.in_session(Session::resized);
                // It belongs to the old size.
                self.drain()?;
                match self.pty.resize(size.into()) {
                    Ok(()) => self.record(&Response::SessionResized(size))?,
                    Err(error) => tracing::warn!(%error, "could not resize a terminal"),
                }
            }
        }
        Ok(())
    }

    /// Records the output that can be read without waiting.
    fn drain(&mut self) -> Result<(), Error> {
        for _ in 0..DRAINED_CHUNKS {
            match rustix::io::read(&self.pty, &mut self.buffer) {
                Ok(read @ 1..) => self.record_output(read)?,
                Err(Errno::INTR) => {}
                Ok(0) | Err(_) => break,
            }
        }
        Ok(())
    }

    /// Records the first `len` bytes of the buffer, which the agent printed.
    fn record_output(&mut self, len: usize) -> Result<(), Error> {
        self.host.watch.in_session(Session::printed);
        let bytes = self.buffer[..len].to_vec();
        let logged = match self.recording {
            Some(_) => self.log.write_all(&bytes).map_err(not_recorded),
            None => Ok(()),
        };
        logged
            .inspect_err(|_| self.recording = None)
            .and_then(|()| self.record(&Response::SessionOutput(SessionOutput { bytes })))
    }

    /// Records `message`. The first failure is returned, and nothing is recorded
    /// after it, because a recording with a gap is of no use.
    fn record(&mut self, message: &Response) -> Result<(), Error> {
        let Some(recording) = &mut self.recording else {
            return Ok(());
        };
        recording
            .append(message, &self.host.recorded)
            .inspect_err(|_| self.recording = None)
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt as _;

    use nook_test_support::TempHome;

    use super::{CHUNK, Host, Recording, Response, SessionOutput, TerminalSize, channel};

    fn output(len: usize) -> Response {
        Response::SessionOutput(SessionOutput {
            bytes: vec![b'x'; len],
        })
    }

    #[tokio::test]
    async fn a_late_and_slow_client_gets_the_whole_recording() {
        let dir = TempHome::new();
        let (Host { recorded, .. }, terminal) = channel();
        let mut recording = Recording::create(dir.path(), u64::MAX).unwrap();
        let mut expected = Vec::new();
        let mut append = |message: Response| {
            recording.append(&message, &recorded).unwrap();
            serde_json::to_writer(&mut expected, &message).unwrap();
            expected.push(b'\n');
        };
        append(output(1));
        let mut client = terminal.attach(TerminalSize::DEFAULT);
        let mut got = client.next().await.unwrap().unwrap();
        append(output(3 * CHUNK));
        append(output(2));
        drop(recorded);

        while let Some(part) = client.next().await.unwrap() {
            got.extend(part);
        }

        assert_eq!(got, expected);
    }

    #[test]
    fn a_recording_over_the_limit_is_an_error() {
        let dir = TempHome::new();
        let (host, _terminal) = channel();
        let mut recording = Recording::create(dir.path(), 100).unwrap();
        recording.append(&output(1), &host.recorded).unwrap();

        let result = recording.append(&output(100), &host.recorded);

        assert_eq!(
            result.unwrap_err().to_string(),
            "the agent printed more than the 0 MiB that Nook records of a session"
        );
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
        let mode = recording.file.metadata().unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
}
