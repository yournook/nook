//! The pseudo-terminal of an interactive agent, and the clients attached to it.
//!
//! The daemon owns the terminal, so the agent goes on when a client leaves. A client gets the
//! recording of all output and sizes from its start, so it can build the same screen as a client
//! that was there all the time (`docs/platform-behavior.md`, section 11). The recording has no name
//! on the disk, so nothing is left of it after the session or a crash.

use std::convert::Infallible;
use std::fs::{self, File};
use std::future::pending;
use std::io::{self, Write};
use std::os::fd::OwnedFd;
use std::os::unix::fs::FileExt as _;
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use pty_process::{Pts, Pty};
use rustix::io::{Errno, fcntl_dupfd_cloexec};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::sync::{mpsc, watch};
use tokio::time::timeout;

use crate::Error;
use crate::records::activity::{Session, Watch};
use crate::run::step::End;
use crate::system::private;
use crate::system::spawn;
use nook_protocol::protocol::{Response, SessionOutput};

pub use nook_protocol::terminal::*;

const CHUNK: usize = 16 * 1024;

const WAITING_INPUT: usize = 16;

/// In bytes. A recording has to be whole to be of use, so an agent that prints more is stopped.
const RECORDING_LIMIT: u64 = 1024 * 1024 * 1024;

/// A terminal holds less than this, but a process that left the session can go on printing.
const DRAINED_CHUNKS: usize = 64;

#[derive(Debug, Clone, Default)]
struct Recorded {
    file: Option<Arc<File>>,
    len: u64,
}

#[derive(Debug)]
pub(crate) struct Host {
    size: watch::Receiver<TerminalSize>,
    input: mpsc::Receiver<Vec<u8>>,
    finished: watch::Receiver<bool>,
    recorded: watch::Sender<Recorded>,
    pub(crate) watch: Watch,
}

#[derive(Debug, Clone)]
pub(crate) struct Terminal {
    pub(crate) watch: Watch,
    clients: Arc<Mutex<Clients>>,
    input: mpsc::Sender<Vec<u8>>,
    finished: watch::Sender<bool>,
    recorded: watch::Receiver<Recorded>,
}

/// Of one client.
#[derive(Debug, Clone)]
pub(crate) struct Keyboard {
    client: u64,
    clients: Arc<Mutex<Clients>>,
    input: mpsc::Sender<Vec<u8>>,
}

/// The terminal has one size for all clients: that of the one who came or typed last. Once that one
/// leaves, it is the size of the one before.
#[derive(Debug)]
struct Clients {
    size: watch::Sender<TerminalSize>,
    next: u64,
    /// The one whose size counts is last.
    all: Vec<(u64, TerminalSize)>,
}

impl Clients {
    fn come(&mut self, size: TerminalSize) -> u64 {
        self.next += 1;
        self.all.push((self.next, size));
        self.follow_last();
        self.next
    }

    fn typed(&mut self, client: u64) {
        if let Some(at) = self.all.iter().position(|(it, _)| *it == client) {
            let client = self.all.remove(at);
            self.all.push(client);
            self.follow_last();
        }
    }

    fn resize(&mut self, client: u64, size: TerminalSize) {
        if let Some((_, known)) = self.all.iter_mut().find(|(it, _)| *it == client) {
            *known = size;
            self.follow_last();
        }
    }

    fn leave(&mut self, client: u64) {
        self.all.retain(|(it, _)| *it != client);
        self.follow_last();
    }

    /// Without any client, the terminal stays as it is.
    fn follow_last(&self) {
        if let Some(&(_, size)) = self.all.last() {
            self.size
                .send_if_modified(|now| std::mem::replace(now, size) != size);
        }
    }
}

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
        clients: Arc::new(Mutex::new(Clients {
            size,
            next: 0,
            all: Vec::new(),
        })),
        input,
        finished: finish,
        recorded: recording,
    };
    (host, terminal)
}

impl Terminal {
    pub(crate) fn attach(&self, size: TerminalSize) -> Attachment {
        let client = lock(&self.clients).come(size);
        Attachment {
            keyboard: Keyboard {
                client,
                clients: Arc::clone(&self.clients),
                input: self.input.clone(),
            },
            recorded: self.recorded.clone(),
            sent: 0,
        }
    }

    pub(crate) fn finish(&self) {
        self.finished.send_replace(true);
    }
}

impl Keyboard {
    pub(crate) fn resize(&self, size: TerminalSize) {
        lock(&self.clients).resize(self.client, size);
    }

    pub(crate) async fn send(&self, bytes: Vec<u8>) {
        lock(&self.clients).typed(self.client);
        // The session has ended if this fails, and nobody reads the input.
        let _ = self.input.send(bytes).await;
    }
}

fn lock(clients: &Mutex<Clients>) -> MutexGuard<'_, Clients> {
    clients.lock().unwrap_or_else(PoisonError::into_inner)
}

/// To drop it is to leave.
#[derive(Debug)]
pub struct Attachment {
    pub(crate) keyboard: Keyboard,
    recorded: watch::Receiver<Recorded>,
    sent: u64,
}

impl Attachment {
    /// `None` once the session has ended. A part can end inside of a message, and the next one then
    /// goes on there.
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

impl Drop for Attachment {
    fn drop(&mut self) {
        lock(&self.keyboard.clients).leave(self.keyboard.client);
    }
}

#[derive(Debug)]
struct Recording {
    file: Arc<File>,
    len: u64,
    limit: u64,
}

impl Recording {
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
                "the agent printed more than the {} MiB that nook records of a session",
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

enum Activity {
    Output(io::Result<usize>),
    InputTaken(io::Result<usize>),
    Input(Vec<u8>),
    Resized,
}

impl Host {
    /// `logs` is the directory for the recording, and `log` gets the output as it is.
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

/// The methods can be cancelled without losing anything.
pub(crate) struct Screen<'h> {
    host: &'h mut Host,
    pty: Pty,
    /// The end of the terminal that the agent has too. If the agent were the last to close it,
    /// macOS would throw away what is not read within less than a second. It is after `pty`, so
    /// that it closes last: closing it can wait for unread output as long as `pty` is open.
    _end_of_agent: OwnedFd,
    /// `None` once it could not be written.
    recording: Option<Recording>,
    log: File,
    input: Vec<u8>,
    output_ended: bool,
    buffer: Vec<u8>,
}

impl Screen<'_> {
    /// Ends when the user has finished the session, also if they already had, or when no output,
    /// input, or size came for `limit`.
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

    /// Does not end if the output cannot be recorded.
    pub(crate) async fn forever(&mut self) -> Infallible {
        loop {
            if let Err(error) = self.step().await {
                tracing::error!(%error, "could not record the end of a session");
            }
        }
    }

    /// Records what the agent printed last, without waiting for more.
    pub(crate) fn finish(mut self) -> Result<(), Error> {
        self.drain()
    }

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
                match self.pty.resize(spawn::size_of(size)) {
                    Ok(()) => self.record(&Response::SessionResized(size))?,
                    Err(error) => tracing::warn!(%error, "could not resize a terminal"),
                }
            }
        }
        Ok(())
    }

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

    /// Nothing is recorded after the first failure, because a recording with a gap is of no use.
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
mod tests;
