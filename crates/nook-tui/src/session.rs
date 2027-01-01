//! The connection to the terminal of an agent, while a conversation is open.

use std::sync::mpsc::{self, Receiver, Sender, SyncSender};
use std::thread;

use nook_client::{Connection, SessionWriter, Subscription, unexpected};
use nook_protocol::account::AccountName;
use nook_protocol::config::Kind;
use nook_protocol::lead::LeadOf;
use nook_protocol::protocol::Response;
use nook_protocol::task::TaskId;
use nook_protocol::terminal::TerminalSize;

use crate::Message;
use crate::daemon::Accesses;
use crate::machine::{MachineId, ProjectKey};

/// With this many messages that wait to be drawn, the thread stops reading, so that an agent that
/// prints without an end does not fill the memory or keep the UI from drawing.
const WAITING: usize = 64;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Command {
    /// `number` is in everything that comes from there.
    Open {
        number: u64,
        project: ProjectKey,
        task: TaskId,
        size: TerminalSize,
    },
    OpenLead {
        number: u64,
        project: ProjectKey,
        size: TerminalSize,
    },
    SignIn {
        number: u64,
        machine: MachineId,
        kind: Kind,
        name: AccountName,
        size: TerminalSize,
    },
    Type(Vec<u8>),
    Resize(TerminalSize),
    Close,
}

#[derive(Debug)]
pub(crate) struct Update {
    pub(crate) number: u64,
    pub(crate) what: What,
}

#[derive(Debug)]
pub(crate) enum What {
    Message(Response),
    /// The session is over for the UI without a word of the daemon about its end.
    Lost(String),
}

#[derive(Debug)]
pub(crate) struct Line {
    writer: SessionWriter,
    /// Has an entry for each message that was not taken in yet.
    waiting: Receiver<()>,
}

#[derive(Debug)]
pub(crate) struct Sessions {
    accesses: Accesses,
    updates: Sender<Message>,
    number: u64,
    line: Option<Line>,
}

impl Sessions {
    pub(crate) fn new(accesses: Accesses, updates: Sender<Message>) -> Self {
        Self {
            accesses,
            updates,
            number: 0,
            line: None,
        }
    }

    /// A command for a session that has ended does nothing: the thread tells about the end.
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
                let ProjectKey { machine, name } = project;
                self.open(number, machine, move |daemon| {
                    daemon.attach(name, task, size)
                });
            }
            (
                Command::OpenLead {
                    number,
                    project,
                    size,
                },
                _,
            ) => {
                let ProjectKey { machine, name } = project;
                self.open(number, machine, move |daemon| {
                    daemon.attach_lead(LeadOf::Project(name), size)
                });
            }
            (
                Command::SignIn {
                    number,
                    machine,
                    kind,
                    name,
                    size,
                },
                _,
            ) => self.open(number, machine, move |daemon| {
                daemon.sign_in(kind, name, size)
            }),
            (Command::Type(bytes), Some(line)) => drop(line.writer.input(&bytes)),
            (Command::Resize(size), Some(line)) => drop(line.writer.resize(size)),
            (Command::Type(_) | Command::Resize(_), None) => {}
            (Command::Close, _) => self.close(),
        }
    }

    fn open(
        &mut self,
        number: u64,
        machine: MachineId,
        begin: impl FnOnce(Connection) -> Opened + Send + 'static,
    ) {
        self.close();
        self.number = number;
        let access = self.accesses[&machine].clone();
        let updates = self.updates.clone();
        thread::spawn(move || {
            let opened = access.connect().and_then(begin);
            if let Err(error) = opened.and_then(|opened| follow(opened, number, &updates)) {
                let what = What::Lost(format!("{error:#}"));
                // The UI may be gone.
                let _ = updates.send(Message::Session(Update { number, what }));
            }
        });
    }

    pub(crate) fn has(&self, number: u64) -> bool {
        self.number == number
    }

    pub(crate) fn attached(&mut self, number: u64, line: Line) {
        if number == self.number {
            self.line = Some(line);
        } else {
            line.writer.detach();
        }
    }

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

type Opened = anyhow::Result<(Subscription, SessionWriter)>;

fn follow(
    (mut reader, writer): (Subscription, SessionWriter),
    number: u64,
    updates: &Sender<Message>,
) -> anyhow::Result<()> {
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
        let ends = matches!(message, Response::SessionEnded | Response::AccountAdded(_));
        let what = What::Message(message);
        let update = Message::Session(Update { number, what });
        // Waits while too much is waiting. Fails once the UI has left the session.
        if note.send(()).is_err() || updates.send(update).is_err() || ends {
            return Ok(());
        }
    }
}
