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
use std::num::NonZeroU16;
use std::os::fd::OwnedFd;
use std::os::unix::fs::FileExt as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use pty_process::{Pts, Pty};
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::io::{Errno, fcntl_dupfd_cloexec};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, mpsc, watch};
use tokio::time::{Instant, sleep, sleep_until, timeout};

use crate::Error;
use crate::records::activity::{Session, Watch};
use crate::run::shell::programs::{AtPrompt, Line};
use crate::run::step::End;
use crate::system::private;
use crate::system::spawn;
#[cfg(doc)]
use nook_protocol::protocol::SessionInput;
use nook_protocol::protocol::{Response, SessionOutput};

pub use nook_protocol::terminal::*;

use mirror::Mirror;

mod mirror;

const CHUNK: usize = 16 * 1024;

const WAITING_INPUT: usize = 16;

/// In bytes. What the clients of a terminal type while its program reads nothing waits in the
/// daemon. Without this, nobody would notice that such a client has left.
const ROOM: usize = 4 * 1024 * 1024;

/// Between a text that the program has read and the enter after it. Agents that take the two for
/// one paste wait for less.
const ENTER_AFTER: Duration = Duration::from_millis(250);
/// How often it looks whether the program has read a text.
const LOOK_AGAIN: Duration = Duration::from_millis(10);

/// In bytes. A recording has to be whole to be of use, so an agent that prints more is stopped.
const RECORDING_LIMIT: u64 = 1024 * 1024 * 1024;

/// A terminal holds less than this, but a process that left the session can go on printing.
const DRAINED_CHUNKS: usize = 64;

/// How much a shell prints before its recording begins anew.
const RENEWED_AFTER: u64 = 64 * 1024 * 1024;

/// How soon a recording is tried again that could not be written.
const TRY_AGAIN: Duration = Duration::from_secs(1);

/// The recording of now.
#[derive(Debug, Clone, Default)]
struct Recorded {
    file: Option<Arc<File>>,
    len: u64,
    /// It goes up with each new file. If it goes up by one, nothing is missing between the two.
    number: u64,
    /// The length of what this one begins with, which was in the one before too.
    head: u64,
    /// The length of the one before.
    before: u64,
}

#[derive(Debug)]
pub(crate) struct Host {
    size: watch::Receiver<TerminalSize>,
    input: mpsc::Receiver<Input>,
    finished: watch::Receiver<bool>,
    recorded: watch::Sender<Recorded>,
    pub(crate) watch: Watch,
}

#[derive(Debug, Clone)]
pub(crate) struct Terminal {
    pub(crate) watch: Watch,
    clients: Arc<Mutex<Clients>>,
    input: mpsc::Sender<Input>,
    /// Less of it is free as long as something typed is not in the terminal yet.
    room: Arc<Semaphore>,
    finished: watch::Sender<bool>,
    recorded: watch::Receiver<Recorded>,
    /// For a shell.
    pub(crate) at_prompt: Option<Arc<AtPrompt>>,
}

#[derive(Debug)]
struct Input {
    bytes: Vec<u8>,
    /// An enter goes after it.
    is_submitted: bool,
    room: OwnedSemaphorePermit,
}

/// Of one client. What it has sent still gets to the program once it is gone.
#[derive(Debug, Clone)]
pub(crate) struct Keyboard {
    client: u64,
    clients: Arc<Mutex<Clients>>,
    typed: mpsc::UnboundedSender<Input>,
    room: Arc<Semaphore>,
}

/// The terminal has one size for all clients: that of the one who came or typed last. Once that one
/// leaves, it is the size of the one before.
#[derive(Debug)]
struct Clients {
    size: watch::Sender<TerminalSize>,
    next: u64,
    /// The one whose size counts is last.
    all: Vec<(u64, TerminalSize)>,
    count: watch::Sender<usize>,
}

/// The daemon keeps every cell, and no screen has as many as these.
const LARGEST: TerminalSize = TerminalSize {
    rows: NonZeroU16::new(1000).unwrap(),
    cols: NonZeroU16::new(2000).unwrap(),
};

fn cut(size: TerminalSize) -> TerminalSize {
    TerminalSize {
        rows: size.rows.min(LARGEST.rows),
        cols: size.cols.min(LARGEST.cols),
    }
}

impl Clients {
    fn come(&mut self, size: TerminalSize) -> u64 {
        let size = cut(size);
        self.next += 1;
        self.all.push((self.next, size));
        self.count.send_replace(self.all.len());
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
            *known = cut(size);
            self.follow_last();
        }
    }

    fn leave(&mut self, client: u64) {
        self.all.retain(|(it, _)| *it != client);
        self.count.send_replace(self.all.len());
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
            count: watch::Sender::default(),
        })),
        input,
        room: Arc::new(Semaphore::new(ROOM)),
        finished: finish,
        recorded: recording,
        at_prompt: None,
    };
    (host, terminal)
}

impl Terminal {
    pub(crate) fn attach(&self, size: TerminalSize) -> Attachment {
        let client = lock(&self.clients).come(size);
        let (typed, to_type) = mpsc::unbounded_channel();
        tokio::spawn(pass_on(to_type, self.input.clone(), self.at_prompt.clone()));
        Attachment {
            keyboard: Keyboard {
                client,
                clients: Arc::clone(&self.clients),
                typed,
                room: Arc::clone(&self.room),
            },
            reads: self.recorded.borrow().clone(),
            recorded: self.recorded.clone(),
            sent: 0,
            is_in_line: false,
            replay: Replay::Waits,
        }
    }

    pub(crate) fn clients(&self) -> usize {
        lock(&self.clients).all.len()
    }

    pub(crate) fn client_count(&self) -> watch::Receiver<usize> {
        lock(&self.clients).count.subscribe()
    }

    /// Whether something typed is not in the terminal yet.
    pub(crate) fn is_typed(&self) -> bool {
        self.room.available_permits() < ROOM
    }

    pub(crate) fn finish(&self) {
        self.finished.send_replace(true);
    }
}

impl Keyboard {
    pub(crate) fn resize(&self, size: TerminalSize) {
        lock(&self.clients).resize(self.client, size);
    }

    /// Waits only if there is no [room](ROOM).
    pub(crate) async fn send(&self, bytes: Vec<u8>) {
        self.put(bytes, false).await;
    }

    /// A text, and then an enter, see [`SessionInput::Submit`].
    pub(crate) async fn submit(&self, bytes: Vec<u8>) {
        self.put(bytes, true).await;
    }

    async fn put(&self, bytes: Vec<u8>, is_submitted: bool) {
        lock(&self.clients).typed(self.client);
        let len = u32::try_from(bytes.len().min(ROOM)).expect("the room is small");
        let room = Arc::clone(&self.room).acquire_many_owned(len).await;
        let room = room.expect("nobody closes it");
        // The session has ended if this fails, and nobody reads the input.
        let _ = self.typed.send(Input {
            bytes,
            is_submitted,
            room,
        });
    }
}

async fn pass_on(
    mut typed: mpsc::UnboundedReceiver<Input>,
    to: mpsc::Sender<Input>,
    at_prompt: Option<Arc<AtPrompt>>,
) {
    while let Some(input) = typed.recv().await {
        if let Some(at_prompt) = &at_prompt {
            at_prompt.before(&input.bytes).await;
        }
        if to.send(input).await.is_err() {
            return;
        }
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
    /// The recording that it is in, which can be an earlier one.
    reads: Recorded,
    sent: u64,
    /// Whether what was sent last ends inside of a message.
    is_in_line: bool,
    replay: Replay,
}

/// What was recorded before the client came.
#[derive(Debug, Clone, Copy)]
enum Replay {
    /// For the first record.
    Waits,
    Until(u64),
    /// The client knows that it has all of it.
    Over,
}

impl Attachment {
    /// `None` once the session has ended. A part can end inside of a message, and the next one then
    /// goes on there.
    pub(crate) async fn next(&mut self) -> io::Result<Option<Vec<u8>>> {
        loop {
            let latest = self.recorded.borrow_and_update().clone();
            let ends_line = self.follow(latest);
            let Recorded { file, len, .. } = self.reads.clone();
            if matches!(self.replay, Replay::Waits) && len > 0 {
                self.replay = Replay::Until(len);
            }
            let end = match self.replay {
                Replay::Until(end) if end == self.sent => {
                    self.replay = Replay::Over;
                    return line(&Response::SessionCaughtUp).map(Some);
                }
                Replay::Until(end) => end,
                Replay::Waits | Replay::Over => len,
            };
            if let Some(file) = file
                && self.sent < end
            {
                let rest = usize::try_from(end - self.sent).unwrap_or(CHUNK);
                let mut part = vec![0; rest.min(CHUNK)];
                file.read_exact_at(&mut part, self.sent)?;
                if ends_line && let Some(end) = part.iter().position(|&byte| byte == b'\n') {
                    part.truncate(end + 1);
                }
                self.is_in_line = part.last() != Some(&b'\n');
                self.sent += part.len() as u64;
                return Ok(Some(part));
            }
            // Fails only if nothing was recorded since it was looked at above.
            if self.recorded.changed().await.is_err() {
                return Ok(None);
            }
        }
    }

    /// Goes on in the recording `latest` once all of the one before is sent, and then with what is
    /// new in it. A client that is too slow for that gets the screen anew. Returns whether only the
    /// message that is being sent is still wanted.
    fn follow(&mut self, latest: Recorded) -> bool {
        if latest.number == self.reads.number {
            self.reads = latest;
            return false;
        }
        let is_next = latest.number == self.reads.number + 1;
        if is_next {
            self.reads.len = latest.before;
        }
        let is_done = if is_next {
            self.sent == self.reads.len
        } else {
            !self.is_in_line
        };
        if !is_done {
            return !is_next;
        }
        self.sent = if is_next { latest.head } else { 0 };
        if matches!(self.replay, Replay::Until(_)) {
            self.replay = Replay::Until(latest.len);
        }
        self.reads = latest;
        false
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
    /// For these, see [`Recorded`].
    number: u64,
    head: u64,
    before: u64,
}

impl Recording {
    /// The file has the name `path` only until this returns. It is a new one: what has the name
    /// already can be a link, and something else would get all of the output.
    fn create(path: &Path, limit: u64) -> Result<Self, Error> {
        let removed = match fs::remove_file(path) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            removed => removed,
        };
        let file = removed
            .and_then(|()| {
                let mut new = private::file();
                new.create_new(true).read(true).write(true).open(path)
            })
            .and_then(|file| fs::remove_file(path).map(|()| file))
            .map_err(not_recorded)?;
        Ok(Self {
            file: Arc::new(file),
            len: 0,
            limit,
            number: 0,
            head: 0,
            before: 0,
        })
    }

    /// One that begins with the screen of now. `has_all` is whether `before` has all of the output.
    fn renewed(
        path: &Path,
        mirror: &Mirror,
        before: &Recorded,
        has_all: bool,
    ) -> Result<Self, Error> {
        let mut new = Self::create(path, RECORDING_LIMIT)?;
        new.write(&Response::SessionResized(mirror.size()))?;
        for part in mirror.drawn().as_bytes().chunks(CHUNK) {
            let bytes = part.to_vec();
            new.write(&Response::SessionOutput(SessionOutput { bytes }))?;
        }
        new.number = before.number + if has_all { 1 } else { 2 };
        (new.head, new.before) = (new.len, before.len);
        Ok(new)
    }

    fn write(&mut self, message: &Response) -> Result<(), Error> {
        let line = line(message).map_err(not_recorded)?;
        let len = self.len + line.len() as u64;
        if len > self.limit {
            return Err(Error::other(format!(
                "the agent printed more than the {} MiB that nook records of a session",
                self.limit / (1024 * 1024)
            )));
        }
        (&*self.file).write_all(&line).map_err(not_recorded)?;
        self.len = len;
        Ok(())
    }

    fn show(&self, clients: &watch::Sender<Recorded>) {
        clients.send_replace(Recorded {
            file: Some(Arc::clone(&self.file)),
            len: self.len,
            number: self.number,
            head: self.head,
            before: self.before,
        });
    }

    fn append(
        &mut self,
        message: &Response,
        clients: &watch::Sender<Recorded>,
    ) -> Result<(), Error> {
        self.write(message)?;
        self.show(clients);
        Ok(())
    }
}

fn line(message: &Response) -> io::Result<Vec<u8>> {
    let mut line = serde_json::to_vec(message).map_err(io::Error::other)?;
    line.push(b'\n');
    Ok(line)
}

fn not_recorded(source: io::Error) -> Error {
    Error::failed("could not record the session", source)
}

enum Activity {
    Output(io::Result<usize>),
    InputTaken(io::Result<usize>),
    Input(Input),
    /// The program has the text that an enter goes after.
    TextRead,
    Enter,
    Resized,
}

impl Host {
    /// `logs` is the directory for the recording, and `log` gets the output as it is.
    pub(crate) fn open(
        &mut self,
        logs: &Path,
        log: Option<File>,
    ) -> Result<(Pts, Screen<'_>), Error> {
        self.open_with(&logs.join("agent.recording"), log, None)
    }

    /// The terminal of a shell goes on whatever it prints, and nothing of that is in a log. It also
    /// answers what a program asks it. No other terminal may have the same `recording`.
    pub(crate) fn open_for_shell(&mut self, recording: &Path) -> Result<(Pts, Screen<'_>), Error> {
        self.open_with(recording, None, Some(RENEWED_AFTER))
    }

    fn open_with(
        &mut self,
        path: &Path,
        log: Option<File>,
        renewed_after: Option<u64>,
    ) -> Result<(Pts, Screen<'_>), Error> {
        let size = *self.size.borrow_and_update();
        let mut recording = Recording::create(path, RECORDING_LIMIT)?;
        recording.append(&Response::SessionResized(size), &self.recorded)?;
        let not_opened = |source| Error::failed("could not open a terminal", source);
        let (pty, pts) = spawn::open_terminal(size).map_err(not_opened)?;
        let end_of_agent =
            fcntl_dupfd_cloexec(&pts, 0).map_err(|errno| not_opened(errno.into()))?;
        let screen = Screen {
            host: self,
            pty,
            end_of_agent,
            recording: Some(recording),
            renewal: renewed_after.map(|after| Renewal {
                mirror: Mirror::new(size),
                path: path.to_owned(),
                after,
                next_try: Instant::now(),
            }),
            log,
            input: Vec::new(),
            typed: None,
            enter: Enter::No,
            output_ended: false,
            buffer: vec![0; CHUNK],
        };
        Ok((pts, screen))
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Enter {
    No,
    OnceRead,
    At(Instant),
}

/// For a recording that begins anew instead of being full.
struct Renewal {
    mirror: Mirror,
    /// For a moment, see [`Recording::create`].
    path: PathBuf,
    /// In bytes.
    after: u64,
    next_try: Instant,
}

/// The methods can be cancelled without losing anything.
pub(crate) struct Screen<'h> {
    host: &'h mut Host,
    pty: Pty,
    /// The end of the terminal that the agent has too. If the agent were the last to close it,
    /// macOS would throw away what is not read within less than a second. It is after `pty`, so
    /// that it closes last: closing it can wait for unread output as long as `pty` is open.
    end_of_agent: OwnedFd,
    /// `None` once it could not be written.
    recording: Option<Recording>,
    renewal: Option<Renewal>,
    log: Option<File>,
    input: Vec<u8>,
    /// For what a client typed of `input`, until that is in the terminal.
    typed: Option<OwnedSemaphorePermit>,
    /// After `input`, and before the next one.
    enter: Enter,
    output_ended: bool,
    buffer: Vec<u8>,
}

impl Screen<'_> {
    /// For who wants to know whether a shell works.
    pub(crate) fn line(&self) -> io::Result<Line> {
        Ok(Line {
            of_nook: fcntl_dupfd_cloexec(&self.pty, 0)?,
            of_shell: fcntl_dupfd_cloexec(&self.end_of_agent, 0)?,
        })
    }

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
            let is_written = self.input.is_empty();
            let enter_at = match self.enter {
                Enter::At(at) => Some(at),
                Enter::No | Enter::OnceRead => None,
            };
            tokio::select! {
                read = output.read(&mut self.buffer), if !self.output_ended => {
                    Activity::Output(read)
                }
                taken = input.write(&self.input), if !is_written => {
                    Activity::InputTaken(taken)
                }
                () = until_read(&self.end_of_agent),
                    if is_written && self.enter == Enter::OnceRead => Activity::TextRead,
                () = sleep_until(enter_at.unwrap_or_else(Instant::now)),
                    if enter_at.is_some() => Activity::Enter,
                Some(input) = self.host.input.recv(),
                    if is_written && self.enter == Enter::No => Activity::Input(input),
                Ok(()) = self.host.size.changed() => Activity::Resized,
                else => pending().await,
            }
        };
        match activity {
            Activity::Output(Ok(read @ 1..)) => self.record_output(read)?,
            // On macOS, the agent has ended. On Linux, `end_of_agent` prevents this.
            Activity::Output(_) => self.output_ended = true,
            Activity::InputTaken(Ok(taken)) => drop(self.input.drain(..taken)),
            Activity::InputTaken(Err(error)) => {
                tracing::debug!(%error, "the agent does not take input");
                self.input.clear();
            }
            Activity::Input(input) => {
                self.typed = Some(input.room);
                if input.is_submitted {
                    self.enter = Enter::OnceRead;
                }
                self.type_in(input.bytes);
            }
            Activity::TextRead => self.enter = Enter::At(Instant::now() + ENTER_AFTER),
            Activity::Enter => {
                self.enter = Enter::No;
                self.type_in(b"\r".to_vec());
            }
            Activity::Resized => {
                let size = *self.host.size.borrow_and_update();
                self.host.watch.in_session(Session::resized);
                // It belongs to the old size.
                self.drain()?;
                match self.pty.resize(spawn::size_of(size)) {
                    Ok(()) => {
                        if let Some(renewal) = &mut self.renewal {
                            renewal.mirror.resize(size);
                        }
                        self.record(&Response::SessionResized(size))?;
                    }
                    Err(error) => tracing::warn!(%error, "could not resize a terminal"),
                }
            }
        }
        if self.input.is_empty() && self.enter == Enter::No {
            self.typed = None;
        }
        Ok(())
    }

    fn type_in(&mut self, bytes: Vec<u8>) {
        let watch = &self.host.watch;
        watch.in_session(|session, now| session.typed(&bytes, now));
        self.input = bytes;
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
        let logged = match (&self.recording, &mut self.log) {
            (Some(_), Some(log)) => log.write_all(&bytes).map_err(not_recorded),
            _ => Ok(()),
        };
        if let Some(renewal) = &mut self.renewal {
            let answers = renewal.mirror.print(&bytes);
            // A program that only asks and reads nothing must not fill the memory.
            if self.input.len() < CHUNK {
                self.input.extend(answers);
            }
        }
        logged
            .inspect_err(|_| self.recording = None)
            .and_then(|()| self.record(&Response::SessionOutput(SessionOutput { bytes })))
    }

    /// Nothing is recorded after the first failure, because a recording with a gap is of no use.
    /// That of a shell begins anew then, and the shell goes on.
    fn record(&mut self, message: &Response) -> Result<(), Error> {
        let recorded = match &mut self.recording {
            Some(recording) => recording.append(message, &self.host.recorded),
            None => Ok(()),
        };
        if recorded.is_err() {
            self.recording = None;
        }
        if self.renewal.is_none() {
            return recorded;
        }
        if let Err(error) = recorded {
            tracing::error!(%error, "could not record what a shell prints");
        }
        self.renew_if_due();
        Ok(())
    }

    fn renew_if_due(&mut self) {
        let Some(renewal) = &mut self.renewal else {
            return;
        };
        let is_due = match &self.recording {
            // A sequence that never ends must not let the recording grow without an end.
            Some(Recording { len, .. }) => {
                let limit = if renewal.mirror.is_between() {
                    renewal.after
                } else {
                    2 * renewal.after
                };
                *len >= limit
            }
            None => true,
        };
        if !is_due || Instant::now() < renewal.next_try {
            return;
        }
        let before = self.host.recorded.borrow().clone();
        let has_all = self.recording.is_some();
        match Recording::renewed(&renewal.path, &renewal.mirror, &before, has_all) {
            Ok(new) => {
                new.show(&self.host.recorded);
                self.recording = Some(new);
            }
            // The clients keep what there is, and the next output tries it again.
            Err(error) => {
                tracing::error!(%error, "could not begin a new recording of a shell");
                renewal.next_try = Instant::now() + TRY_AGAIN;
            }
        }
    }
}

/// A program that is busy reads what is typed only later.
async fn until_read(end_of_agent: &OwnedFd) {
    // Without an answer, only the time counts.
    while unread(end_of_agent).is_ok_and(|unread| unread > 0) {
        sleep(LOOK_AGAIN).await;
    }
}

pub(crate) fn unread(end_of_agent: &OwnedFd) -> rustix::io::Result<u64> {
    // Linux passes on what was typed a moment later, and counts it only then. This makes it do that.
    poll(
        &mut [PollFd::new(end_of_agent, PollFlags::IN)],
        Some(&Timespec::default()),
    )?;
    rustix::io::ioctl_fionread(end_of_agent)
}

#[cfg(test)]
mod tests;
