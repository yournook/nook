//! The terminal of an agent, while somebody talks with it.

use std::thread;

use nook_client::{SessionWriter, Subscription, unexpected};
use nook_protocol::protocol::{Response, SessionOutput};
use nook_protocol::terminal::TerminalSize;

use crate::Machine;
use crate::ask::{Answer, Failure};
use crate::clean::one_line;
use crate::snapshot::{ProjectKey, TaskKey};

/// In this order from the start of the session, so that the screen is the same for everybody.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Shown {
    /// For a terminal emulator. A character or an escape sequence can go on in the next one.
    Output(Vec<u8>),
    /// The output after this is for a terminal of this size.
    Resized(TerminalSize),
    /// The last one: the agent has ended.
    Ended,
    /// The last one: the connection has ended, and the agent goes on. Attach again to go on.
    Lost(String),
}

/// To drop it leaves the conversation. The agent goes on, and still gets what was typed.
pub struct Session {
    writer: Option<SessionWriter>,
}

impl Session {
    /// The bytes that a terminal sends for the keys.
    pub fn type_in(&self, bytes: &[u8]) {
        if let Some(writer) = &self.writer {
            // It fails only if the session has ended, which the reading thread tells.
            let _ = writer.input(bytes);
        }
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
    /// `show` is called from a thread of its own. Nothing more is read while it blocks, so an agent
    /// that prints without an end does not fill the memory.
    pub fn attach(
        &self,
        key: &TaskKey,
        size: TerminalSize,
        show: impl FnMut(Shown) + Send + 'static,
    ) -> Answer<Session> {
        let daemon = self.connect_to(&key.machine)?;
        let opened = daemon.attach(key.project.clone(), key.task, size);
        Ok(follow(opened.map_err(Failure::from)?, show))
    }

    /// Like [`Machine::attach`], with the lead of a project, which has to run.
    pub fn attach_lead(
        &self,
        key: &ProjectKey,
        size: TerminalSize,
        show: impl FnMut(Shown) + Send + 'static,
    ) -> Answer<Session> {
        let daemon = self.connect_to(&key.machine)?;
        let opened = daemon.attach_lead(key.project.clone(), size);
        Ok(follow(opened.map_err(Failure::from)?, show))
    }
}

fn follow(
    (mut reader, writer): (Subscription, SessionWriter),
    mut show: impl FnMut(Shown) + Send + 'static,
) -> Session {
    thread::spawn(move || {
        loop {
            let shown = match reader.next() {
                Ok(Response::SessionOutput(SessionOutput { bytes })) => Shown::Output(bytes),
                Ok(Response::SessionResized(size)) => Shown::Resized(size),
                Ok(Response::SessionEnded) => Shown::Ended,
                Ok(other) => Shown::Lost(one_line(&unexpected(other).to_string())),
                Err(error) => Shown::Lost(one_line(&error.to_string())),
            };
            let is_last = matches!(shown, Shown::Ended | Shown::Lost(_));
            show(shown);
            if is_last {
                return;
            }
        }
    });
    Session {
        writer: Some(writer),
    }
}
