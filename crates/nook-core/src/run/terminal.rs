//! The pseudo-terminal of an interactive agent, and the clients attached to it.
//!
//! The daemon owns the terminal, so the agent goes on when a client leaves. A client gets the
//! recording of all output and sizes from its start, so it can build the same screen as a client
//! that was there all the time (`docs/platform-behavior.md`, section 11). The recording has no name
//! on the disk, so nothing is left of it after the session or a crash.

use std::collections::VecDeque;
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
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::io::{Errno, fcntl_dupfd_cloexec};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::sync::{mpsc, watch};
use tokio::time::{Instant, sleep, sleep_until, timeout};

use crate::Error;
use crate::records::activity::{BREAKS, ENTER, ESCAPE, Session, Watch, keys_in};
use crate::run::step::End;
use crate::run::talk::{Talk, WatchesTerminal};
use crate::system::private;
use crate::system::spawn;
use nook_agent::chat::Look;
use nook_protocol::chat::{ChatNow, TextOutcome, Turn};
#[cfg(doc)]
use nook_protocol::protocol::SessionInput;
use nook_protocol::protocol::{Response, SessionOutput, SessionPlace};

pub use nook_protocol::terminal::*;

use hand_over::{Handed, Waits};
use sight::Sight;

mod hand_over;
mod sight;

const CHUNK: usize = 16 * 1024;

const WAITING_INPUT: usize = 16;

/// Between a text that the program has read and the enter after it. Agents that take the two for
/// one paste wait for less.
const ENTER_AFTER: Duration = Duration::from_millis(250);
/// How often it looks whether the program has read a text.
const LOOK_AGAIN: Duration = Duration::from_millis(10);
/// What the agent says and what its terminal shows agree within less time.
const SURE_WITHIN: Duration = Duration::from_secs(2);
/// An agent says within less time that it was broken off.
const BREAKS_WITHIN: Duration = Duration::from_millis(500);
/// A program that has not read a text by then gets no enter for it.
const READ_WITHIN: Duration = Duration::from_secs(5);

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
    input: mpsc::Receiver<Input>,
    finished: watch::Receiver<bool>,
    recorded: watch::Sender<Recorded>,
    pub(crate) watch: Watch,
    pub(crate) talk: Talk,
}

#[derive(Debug, Clone)]
pub(crate) struct Terminal {
    pub(crate) watch: Watch,
    pub(crate) talk: Talk,
    handed: Handed,
    clients: Arc<Mutex<Clients>>,
    input: mpsc::Sender<Input>,
    finished: watch::Sender<bool>,
    recorded: watch::Receiver<Recorded>,
    /// See [`SessionPlace::recording`].
    recording: Arc<str>,
}

#[derive(Debug)]
enum Input {
    Keys(Vec<u8>),
    /// A text that an enter goes after.
    Text(Vec<u8>, Submitted),
    /// It becomes a text once it is typed, unless it is refused.
    HandedOver(Waits, Submitted),
    /// Ends the turn of the agent.
    BreakOff,
}

/// Tells whether the enter was typed, also if nobody gets to it.
#[derive(Debug)]
struct Submitted {
    told: mpsc::UnboundedSender<bool>,
    is_entered: bool,
    /// Nobody looks at the terminal meanwhile, as somebody does who types there.
    is_handed_over: bool,
    /// Until then, nook waits for the terminal to show where the text goes.
    sure_by: Instant,
}

impl Drop for Submitted {
    fn drop(&mut self) {
        // It fails only if the client has left.
        let _ = self.told.send(self.is_entered);
    }
}

/// Of one client.
#[derive(Debug, Clone)]
pub(crate) struct Keyboard {
    client: u64,
    clients: Arc<Mutex<Clients>>,
    input: mpsc::Sender<Input>,
    told: mpsc::UnboundedSender<bool>,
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
    let (watch, talk) = (Watch::default(), Talk::default());
    let host = Host {
        size: wanted_size,
        input: typed,
        finished,
        recorded,
        watch: watch.clone(),
        talk: talk.clone(),
    };
    let terminal = Terminal {
        watch,
        talk,
        handed: Handed::default(),
        clients: Arc::new(Mutex::new(Clients {
            size,
            next: 0,
            all: Vec::new(),
        })),
        input,
        finished: finish,
        recorded: recording,
        recording: format!("{:016x}", fastrand::u64(..)).into(),
    };
    (host, terminal)
}

impl Terminal {
    pub(crate) fn attach(&self, size: TerminalSize) -> Attachment {
        let client = lock(&self.clients).come(size);
        let (told, submitted) = mpsc::unbounded_channel();
        Attachment {
            keyboard: Keyboard {
                client,
                clients: Arc::clone(&self.clients),
                input: self.input.clone(),
                told,
            },
            submitted,
            _watches: self.talk.watch_terminal(),
            recorded: self.recorded.clone(),
            recording: Arc::clone(&self.recording),
            has_chat: self.talk.chat().is_some(),
            place: None,
            sent: 0,
            is_in_line: false,
            replay: Replay::Waits,
        }
    }

    pub(crate) fn finish(&self) {
        self.finished.send_replace(true);
    }

    pub(crate) fn has_ended(&self) -> bool {
        self.recorded.has_changed().is_err()
    }

    pub(crate) fn chat_now(&self) -> ChatNow {
        let now = self.talk.now(&self.watch, &self.recording);
        ChatNow {
            // What nook itself types is in the field for a moment too.
            has_unsent_text: now.has_unsent_text && !self.handed.is_busy(),
            ..now
        }
    }

    /// Breaks off what the agent does, and returns whether it did something. Otherwise the key
    /// would do something else, such as refuse what the agent asks. The `recording` is that of the
    /// program that the person saw work.
    pub(crate) async fn break_off(&self, recording: &str) -> bool {
        if recording != &*self.recording || self.talk.turn(&self.watch) != Turn::Working {
            return false;
        }
        // With the keys of Vim, the first one only leaves the field.
        for _ in 0..2 {
            // The session has ended if this fails.
            let _ = self.input.send(Input::BreakOff).await;
            let is_over = self.talk.until(|talk| !talk.can_break_off());
            if timeout(BREAKS_WITHIN, is_over).await.is_ok() {
                break;
            }
        }
        true
    }
}

impl Keyboard {
    pub(crate) fn resize(&self, size: TerminalSize) {
        lock(&self.clients).resize(self.client, size);
    }

    pub(crate) async fn send(&self, bytes: Vec<u8>) {
        self.put(Input::Keys(bytes)).await;
    }

    /// A text, and then an enter, see [`SessionInput::Submit`].
    pub(crate) async fn submit(&self, bytes: Vec<u8>) {
        let of = Submitted {
            told: self.told.clone(),
            is_entered: false,
            is_handed_over: false,
            sure_by: Instant::now(),
        };
        self.put(Input::Text(bytes, of)).await;
    }

    async fn put(&self, input: Input) {
        lock(&self.clients).typed(self.client);
        // The session has ended if this fails, and nobody reads the input.
        let _ = self.input.send(input).await;
    }
}

fn lock(clients: &Mutex<Clients>) -> MutexGuard<'_, Clients> {
    clients.lock().unwrap_or_else(PoisonError::into_inner)
}

/// To drop it is to leave.
#[derive(Debug)]
pub struct Attachment {
    pub(crate) keyboard: Keyboard,
    /// One for each text that this client submitted.
    submitted: mpsc::UnboundedReceiver<bool>,
    _watches: WatchesTerminal,
    recorded: watch::Receiver<Recorded>,
    recording: Arc<str>,
    has_chat: bool,
    /// Where the client says that it is, until it was told where it goes on.
    place: Option<SessionPlace>,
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
    /// Without a place, the client gets everything, and is not told that it does.
    pub(crate) fn from(mut self, place: Option<SessionPlace>) -> Self {
        self.place = place;
        self
    }

    /// A place that cannot be one of this recording counts as its start.
    fn find(&mut self, place: &SessionPlace, recorded: &Recorded) -> io::Result<Vec<u8>> {
        let mut last = [0];
        if let Some(before) = place.at.checked_sub(1)
            && let Some(file) = &recorded.file
            && *place.recording == *self.recording
            && place.at <= recorded.len
        {
            file.read_exact_at(&mut last, before)?;
        }
        if last == *b"\n" {
            self.sent = place.at;
        }
        line(&Response::SessionFound {
            place: SessionPlace {
                recording: self.recording.to_string(),
                at: self.sent,
            },
            has_chat: self.has_chat,
        })
    }

    /// `None` once the session has ended. A part can end inside of a message, and the next one then
    /// goes on there.
    pub(crate) async fn next(&mut self) -> io::Result<Option<Vec<u8>>> {
        loop {
            if !self.is_in_line
                && let Ok(is_entered) = self.submitted.try_recv()
            {
                return line(&Response::SessionSubmitted { is_entered }).map(Some);
            }
            let recorded = self.recorded.borrow_and_update().clone();
            if matches!(self.replay, Replay::Waits) && recorded.len > 0 {
                self.replay = Replay::Until(recorded.len);
                if let Some(place) = self.place.take() {
                    return self.find(&place, &recorded).map(Some);
                }
            }
            let Recorded { file, len } = recorded;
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
                if !self.submitted.is_empty()
                    && let Some(end) = part.iter().position(|&byte| byte == b'\n')
                {
                    part.truncate(end + 1);
                }
                self.is_in_line = part.last() != Some(&b'\n');
                self.sent += part.len() as u64;
                return Ok(Some(part));
            }
            tokio::select! {
                // It fails only if nothing was recorded since it was looked at above.
                changed = self.recorded.changed() => if changed.is_err() {
                    return Ok(None);
                },
                Some(is_entered) = self.submitted.recv() => {
                    return line(&Response::SessionSubmitted { is_entered }).map(Some);
                }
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
        clients.send_replace(Recorded {
            file: Some(Arc::clone(&self.file)),
            len,
        });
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
    NotRead,
    Enter,
    LookAgain,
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
            end_of_agent,
            recording: Some(recording),
            log,
            input: Vec::new(),
            enter: Enter::No,
            asked: 0,
            waiting: VecDeque::new(),
            looks_again_at: None,
            sight: None,
            output_ended: false,
            buffer: vec![0; CHUNK],
        };
        Ok((pts, screen))
    }
}

#[derive(Debug)]
enum Enter {
    No,
    OnceRead { until: Instant, of: Submitted },
    At(Instant, Submitted),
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
    log: File,
    input: Vec<u8>,
    /// After `input`, and before the next one.
    enter: Enter,
    /// How many questions the agent had asked when the text was typed that the enter goes after.
    asked: u64,
    /// What came since the text that an enter goes after.
    waiting: VecDeque<Input>,
    /// For the first one that waits.
    looks_again_at: Option<Instant>,
    /// Only of an agent with a chat.
    sight: Option<Sight>,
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
        let takes_next = self.input.is_empty()
            && matches!(self.enter, Enter::No)
            && self.looks_again_at.is_none();
        if takes_next && let Some(input) = self.waiting.pop_front() {
            self.begin(input);
            return Ok(());
        }
        let activity = {
            let (mut output, mut input) = self.pty.split();
            let is_written = self.input.is_empty();
            let now = Instant::now();
            let (gives_up_at, enter_at) = match self.enter {
                Enter::No => (None, None),
                Enter::OnceRead { until, .. } => (Some(until), None),
                Enter::At(at, _) => (None, Some(at)),
            };
            tokio::select! {
                read = output.read(&mut self.buffer), if !self.output_ended => {
                    Activity::Output(read)
                }
                taken = input.write(&self.input), if !is_written => {
                    Activity::InputTaken(taken)
                }
                () = until_read(&self.end_of_agent),
                    if is_written && gives_up_at.is_some() => Activity::TextRead,
                () = sleep_until(gives_up_at.unwrap_or(now)),
                    if gives_up_at.is_some() => Activity::NotRead,
                () = sleep_until(enter_at.unwrap_or(now)),
                    if enter_at.is_some() => Activity::Enter,
                () = sleep_until(self.looks_again_at.unwrap_or(now)),
                    if self.looks_again_at.is_some() => Activity::LookAgain,
                Some(input) = self.host.input.recv(),
                    if is_written || gives_up_at.is_some() => Activity::Input(input),
                Ok(()) = self.host.size.changed() => Activity::Resized,
                else => pending().await,
            }
        };
        match activity {
            Activity::Output(Ok(read @ 1..)) => self.record_output(read)?,
            // On macOS, the agent has ended. On Linux, `end_of_agent` prevents this.
            Activity::Output(_) => self.output_ended = true,
            Activity::InputTaken(Ok(taken)) => {
                self.input.drain(..taken);
            }
            Activity::InputTaken(Err(error)) => {
                tracing::debug!(%error, "the agent does not take input");
                self.input.clear();
                self.give_up_enter();
            }
            Activity::Input(input) if takes_next => self.begin(input),
            Activity::Input(input) => {
                let breaks = match &input {
                    Input::Keys(keys) => BREAKS.contains(&&keys[..]),
                    Input::BreakOff => true,
                    Input::Text(..) | Input::HandedOver(..) => false,
                };
                self.waiting.push_back(input);
                if breaks || self.waiting.len() > WAITING_INPUT {
                    self.give_up_enter();
                }
            }
            Activity::TextRead => {
                if let Enter::OnceRead { mut of, .. } =
                    std::mem::replace(&mut self.enter, Enter::No)
                {
                    let at = Instant::now() + ENTER_AFTER;
                    of.sure_by = at + SURE_WITHIN;
                    self.enter = Enter::At(at, of);
                }
            }
            Activity::NotRead => self.give_up_enter(),
            // It would answer the question.
            Activity::Enter if self.host.talk.asked() != self.asked => self.give_up_enter(),
            Activity::Enter => self.press_enter(),
            Activity::LookAgain => self.looks_again_at = None,
            Activity::Resized => {
                let size = *self.host.size.borrow_and_update();
                self.host.watch.in_session(Session::resized);
                // It belongs to the old size.
                self.drain()?;
                if let Some(sight) = &mut self.sight {
                    sight.resized(size);
                }
                match self.pty.resize(spawn::size_of(size)) {
                    Ok(()) => self.record(&Response::SessionResized(size))?,
                    Err(error) => tracing::warn!(%error, "could not resize a terminal"),
                }
            }
        }
        Ok(())
    }

    fn begin(&mut self, input: Input) {
        let (keys, of) = match input {
            Input::Keys(keys) => return self.type_in(keys),
            Input::BreakOff => {
                // It may have taken all of its prompts into the turn that is over.
                if self.host.talk.is_in_turn() || self.look() == Look::Works {
                    self.type_in(vec![ESCAPE]);
                }
                return;
            }
            Input::Text(keys, of) => (keys, of),
            Input::HandedOver(waits, of) => match waits.keys(self.host, self.look()) {
                Ok(keys) => (keys, of),
                Err(TextOutcome::Unclear) if Instant::now() < of.sure_by => {
                    self.waiting.push_front(Input::HandedOver(waits, of));
                    self.looks_again_at = Some(Instant::now() + LOOK_AGAIN);
                    return;
                }
                Err(outcome) => return waits.refuse(outcome),
            },
        };
        self.enter = Enter::OnceRead {
            until: Instant::now() + READ_WITHIN,
            of,
        };
        self.asked = self.host.talk.asked();
        self.type_in(keys);
    }

    fn press_enter(&mut self) {
        let Enter::At(_, mut of) = std::mem::replace(&mut self.enter, Enter::No) else {
            return;
        };
        if of.is_handed_over
            && !takes_text(&self.host.talk.sure_turn(&self.host.watch), self.look())
        {
            if Instant::now() < of.sure_by {
                self.enter = Enter::At(Instant::now() + LOOK_AGAIN, of);
            } else {
                self.give_up_enter();
            }
            return;
        }
        of.is_entered = true;
        self.type_in(b"\r".to_vec());
    }

    fn look(&self) -> Look {
        let chat = self.host.talk.chat();
        let look = self.sight.as_ref().zip(chat);
        look.map_or(Look::Other, |(sight, chat)| sight.look(chat))
    }

    /// The text stays without an enter, so another one after it would become one with it.
    fn give_up_enter(&mut self) {
        self.looks_again_at = None;
        self.enter = Enter::No;
        for input in std::mem::take(&mut self.waiting) {
            match input {
                Input::Keys(_) | Input::BreakOff => self.waiting.push_back(input),
                Input::Text(..) => {}
                Input::HandedOver(waits, _) => waits.refuse(TextOutcome::Unclear),
            }
        }
    }

    fn type_in(&mut self, bytes: Vec<u8>) {
        let Host { watch, talk, .. } = &*self.host;
        let keys = keys_in(&bytes);
        let is_key = !keys.is_empty();
        let answers = is_key && talk.pressed();
        watch.in_session(|session, now| {
            if answers {
                session.answered(&keys, now);
                return;
            }
            let runs_command = session.unsent().first().or(keys.first()) == Some(&b'!');
            let is_message = session.typed(&keys, now);
            if is_message && !runs_command {
                talk.sent(now);
            } else if keys[..] == [ENTER] || BREAKS.contains(&&keys[..]) {
                talk.closed_menu();
            }
        });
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
        if self.host.talk.chat().is_some() {
            let size = *self.host.size.borrow();
            let sight = self.sight.get_or_insert_with(|| Sight::new(size));
            sight.printed(&bytes);
        }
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

/// Whether the next text goes into the field of the agent, and not into a dialog.
fn takes_text(turn: &Turn, look: Look) -> bool {
    match turn {
        Turn::Working => look == Look::Works,
        Turn::Ready => look != Look::Other,
        Turn::Starting | Turn::Asks(_) | Turn::Unclear => false,
    }
}

/// A program that is busy reads what is typed only later.
async fn until_read(end_of_agent: &OwnedFd) {
    // Without an answer, only the time counts.
    while unread(end_of_agent).is_ok_and(|unread| unread > 0) {
        sleep(LOOK_AGAIN).await;
    }
}

fn unread(end_of_agent: &OwnedFd) -> rustix::io::Result<u64> {
    // Linux passes on what was typed a moment later, and counts it only then. This makes it do that.
    poll(
        &mut [PollFd::new(end_of_agent, PollFlags::IN)],
        Some(&Timespec::default()),
    )?;
    rustix::io::ioctl_fionread(end_of_agent)
}

#[cfg(test)]
mod tests;
