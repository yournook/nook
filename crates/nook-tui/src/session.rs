//! The connection to the terminal of an agent, while a conversation is open.
//!
//! The state of the UI says what to do with it as a [`Command`]. A thread passes on
//! what comes from the daemon.

use std::sync::mpsc::{self, Receiver, Sender, SyncSender};
use std::thread;

use anyhow::bail;
use nook_client::{Attempt, SessionWriter, attempt, unexpected};
use nook_core::paths::NookDir;
use nook_core::project::ProjectName;
use nook_core::protocol::Response;
use nook_core::task::TaskId;
use nook_core::terminal::TerminalSize;

use crate::Message;
use crate::daemon::RUNS_OTHER_VERSION;

/// How many messages of a session may wait to be drawn. Then the thread stops
/// reading, so that an agent that prints without an end does not fill the memory or
/// keep the UI from drawing.
const WAITING: usize = 64;

/// What the UI does to the terminal of an agent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Command {
    /// Attach to the agent of `task`, in place of an earlier session. `number` is in
    /// everything that comes from there.
    Open {
        number: u64,
        project: ProjectName,
        task: TaskId,
        size: TerminalSize,
    },
    Type(Vec<u8>),
    Resize(TerminalSize),
    /// Detach. The agent goes on.
    Close,
}

/// What comes from a session.
#[derive(Debug)]
pub(crate) struct Update {
    pub(crate) number: u64,
    pub(crate) what: What,
}

#[derive(Debug)]
pub(crate) enum What {
    Message(Response),
    /// The session is over for the UI without a word of the daemon about its end,
    /// and why.
    Lost(String),
}

/// The way to the agent.
#[derive(Debug)]
pub(crate) struct Line {
    writer: SessionWriter,
    /// Has an entry for each message that was not taken in yet.
    waiting: Receiver<()>,
}

/// The session that is open.
#[derive(Debug)]
pub(crate) struct Sessions {
    nook: NookDir,
    updates: Sender<Message>,
    /// The number of the session that was opened last.
    number: u64,
    line: Option<Line>,
}

impl Sessions {
    pub(crate) fn new(nook: NookDir, updates: Sender<Message>) -> Self {
        Self {
            nook,
            updates,
            number: 0,
            line: None,
        }
    }

    /// Does what `command` says. One for a session that has ended does nothing: the
    /// thread tells about the end.
    pub(crate) fn run(&mut self, command: Command) {
        match (command, &self.line) {
            (
                Command::Open {
                    number,
                    project,
                    task,
                    size,
                },
                _,
            ) => {
                self.close();
                self.number = number;
                let nook = self.nook.clone();
                let updates = self.updates.clone();
                thread::spawn(move || {
                    let session = (number, task, size);
                    if let Err(error) = follow(&nook, project, session, &updates) {
                        let what = What::Lost(format!("{error:#}"));
                        // The UI may be gone.
                        let _ = updates.send(Message::Session(Update { number, what }));
                    }
                });
            }
            (Command::Type(bytes), Some(line)) => drop(line.writer.input(&bytes)),
            (Command::Resize(size), Some(line)) => drop(line.writer.resize(size)),
            (Command::Type(_) | Command::Resize(_), None) => {}
            (Command::Close, _) => self.close(),
        }
    }

    /// Keeps the way to the agent, unless another session was opened meanwhile.
    pub(crate) fn attached(&mut self, number: u64, line: Line) {
        if number == self.number {
            self.line = Some(line);
        } else {
            line.writer.detach();
        }
    }

    /// Notes that a message of the session was taken in.
    pub(crate) fn taken(&self, number: u64) {
        if let Some(line) = self.line.as_ref().filter(|_| number == self.number) {
            // Fails only once the thread has ended.
            let _ = line.waiting.try_recv();
        }
    }

    fn close(&mut self) {
        // Nothing has this number, so a line that comes late is closed too.
        self.number = 0;
        if let Some(line) = self.line.take() {
            // Waits for the last input, which must not hold up the UI.
            thread::spawn(move || line.writer.detach());
        }
    }
}

impl Drop for Sessions {
    /// The agent gets what was typed right before the UI ends.
    fn drop(&mut self) {
        if let Some(line) = self.line.take() {
            line.writer.detach();
        }
    }
}

/// Attaches to the agent and passes its messages on until the session ends. Never
/// starts a daemon, like the rest of the UI.
fn follow(
    nook: &NookDir,
    project: ProjectName,
    (number, task, size): (u64, TaskId, TerminalSize),
    updates: &Sender<Message>,
) -> anyhow::Result<()> {
    let connection = match attempt(nook)? {
        Attempt::Ready(connection) => connection,
        Attempt::NotRunning | Attempt::Stopping => bail!("the daemon does not run"),
        Attempt::OtherVersion { .. } => bail!(RUNS_OTHER_VERSION),
    };
    let (mut reader, writer) = connection.attach(project, task, size)?;
    let (note, waiting): (SyncSender<()>, _) = mpsc::sync_channel(WAITING);
    let line = Line { writer, waiting };
    if updates.send(Message::Attached(number, line)).is_err() {
        return Ok(());
    }
    loop {
        let message = match reader.next()? {
            error @ Response::Error { .. } => return Err(unexpected(error)),
            message => message,
        };
        let ends = message == Response::SessionEnded;
        let what = What::Message(message);
        let update = Message::Session(Update { number, what });
        // Waits while too much is waiting. Fails once the UI has left the session.
        if note.send(()).is_err() || updates.send(update).is_err() || ends {
            return Ok(());
        }
    }
}
