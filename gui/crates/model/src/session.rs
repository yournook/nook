//! The terminal of an agent, while somebody talks with it.

use std::io::ErrorKind;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::thread;

use nook_client::{SessionWriter, Subscription, unexpected};
use nook_protocol::chat::{ChatNow, Entry};
use nook_protocol::protocol::{ErrorCode, Response, SessionOutput, SessionPlace};
use nook_protocol::terminal::TerminalSize;
use nook_words::say;

use crate::Machine;
use crate::ask::{Answer, Failure};
use crate::clean::one_line;
use crate::open::Carrier;
use crate::talk::Whom;

/// In this order from the start of the session, so that the screen is the same for everybody.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Shown {
    /// The first one in a terminal. What comes next is for the terminal from before if it goes on,
    /// and otherwise for an empty one.
    Found {
        goes_on: bool,
        has_chat: bool,
    },
    /// For a terminal emulator. A character or an escape sequence can go on in the next one.
    Output(Vec<u8>),
    /// The output after this is for a terminal of this size.
    Resized(TerminalSize),
    /// What was printed before this client came has all been shown.
    CaughtUp,
    /// For each text in its order, whether an enter went after it. See [`Session::submit`].
    Submitted(bool),
    /// In a chat, what was said from the entry with this number on. What was known from there on
    /// counts no more.
    Entries {
        from: u64,
        entries: Vec<Entry>,
        has_earlier: bool,
    },
    Now(ChatNow),
    /// The last one: this agent has only its terminal.
    NoChat,
    /// The last one: the agent has ended.
    Ended,
    /// The last one: the daemon says why there is nobody to talk with.
    Refused(String),
    /// The last one: the connection has ended, and the agent goes on. Attach again to go on.
    Lost(String),
}

/// To drop it leaves the conversation. The agent goes on, and still gets what was typed.
pub struct Session {
    writer: Option<SessionWriter>,
    carrier: Option<Arc<dyn Carrier>>,
}

/// What was typed, until the machine has it.
pub struct OnItsWay {
    /// `None` once it was written to the connection.
    written: Option<Receiver<()>>,
}

impl Session {
    /// The bytes that a terminal sends for the keys.
    pub fn type_in(&self, bytes: &[u8]) {
        if let Some(writer) = &self.writer {
            // It fails only if the session has ended, which the reading thread tells.
            let _ = writer.input(bytes);
        }
    }

    /// A text as a terminal pastes it. The daemon types an enter after it.
    pub fn submit(&self, text: &[u8]) {
        if let Some(writer) = &self.writer {
            let _ = writer.submit(text);
        }
    }

    /// All that was typed until now.
    #[must_use]
    pub fn on_its_way(&self) -> OnItsWay {
        let written = self.writer.as_ref().map(SessionWriter::written);
        OnItsWay { written }
    }

    #[must_use]
    pub fn has_arrived(&self, sent: &mut OnItsWay) -> bool {
        if let Some(written) = &sent.written {
            match written.try_recv() {
                Ok(()) => sent.written = None,
                Err(TryRecvError::Empty | TryRecvError::Disconnected) => return false,
            }
        }
        self.carrier.as_ref().is_none_or(|it| it.has_all())
    }

    pub fn resize(&self, size: TerminalSize) {
        if let Some(writer) = &self.writer {
            let _ = writer.resize(size);
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        if let Some(writer) = self.writer.take() {
            // Waits for the last input, which must not hold up the app.
            thread::spawn(move || writer.detach());
        }
    }
}

impl Machine {
    /// Goes on with the output at `place`, which the last connection told. `show` is called from a
    /// thread of its own, with the place after what it shows. Nothing more is read while it blocks,
    /// so an agent that prints without an end does not fill the memory. A lead has to run.
    pub(crate) fn attach(
        &self,
        whom: &Whom,
        size: TerminalSize,
        place: SessionPlace,
        show: impl FnMut(Shown, &SessionPlace) + Send + 'static,
    ) -> Answer<Session> {
        self.must_be(whom.machine())?;
        let (daemon, carrier) = self.connect_carried()?;
        let opened = daemon.attach_at(whom.agent(), size, place);
        Ok(follow(opened.map_err(Failure::from)?, carrier, show))
    }

    /// The conversation as a chat, from its `last` entries on.
    pub(crate) fn follow_chat(
        &self,
        whom: &Whom,
        last: usize,
        show: impl FnMut(Shown, &SessionPlace) + Send + 'static,
    ) -> Answer<Session> {
        self.must_be(whom.machine())?;
        let (daemon, carrier) = self.connect_carried()?;
        let opened = daemon.follow_chat(whom.agent(), last);
        Ok(follow(opened.map_err(Failure::from)?, carrier, show))
    }
}

fn follow(
    (mut reader, writer): (Subscription, SessionWriter),
    carrier: Option<Arc<dyn Carrier>>,
    mut show: impl FnMut(Shown, &SessionPlace) + Send + 'static,
) -> Session {
    thread::spawn(move || {
        loop {
            let shown = match reader.next() {
                Ok(Response::SessionFound { place, has_chat }) => Shown::Found {
                    goes_on: place.at > 0,
                    has_chat,
                },
                Ok(Response::SessionOutput(SessionOutput { bytes })) => Shown::Output(bytes),
                Ok(Response::SessionResized(size)) => Shown::Resized(size),
                Ok(Response::SessionCaughtUp) => Shown::CaughtUp,
                Ok(Response::SessionSubmitted { is_entered }) => Shown::Submitted(is_entered),
                Ok(Response::ChatEntries {
                    from,
                    entries,
                    has_earlier,
                }) => Shown::Entries {
                    from,
                    entries,
                    has_earlier,
                },
                Ok(Response::ChatNow(now)) => Shown::Now(now),
                Ok(Response::SessionEnded) => Shown::Ended,
                Ok(Response::Error {
                    code: ErrorCode::NoChat,
                    ..
                }) => Shown::NoChat,
                Ok(error @ Response::Error { .. }) => {
                    Shown::Refused(one_line(&unexpected(error).to_string()))
                }
                Ok(other) => Shown::Lost(one_line(&unexpected(other).to_string())),
                Err(error) if error.kind() == ErrorKind::UnexpectedEof => {
                    Shown::Lost(say!("the connection ended").to_owned())
                }
                Err(error) => Shown::Lost(one_line(&error.to_string())),
            };
            let is_last = matches!(
                shown,
                Shown::Ended | Shown::NoChat | Shown::Refused(_) | Shown::Lost(_)
            );
            show(shown, reader.place());
            if is_last {
                return;
            }
        }
    });
    Session {
        writer: Some(writer),
        carrier,
    }
}
