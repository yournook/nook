//! Talking with the lead of a project or a group, and reading what was said.

use nook_core::protocol::{LeadKey, Request};
use nook_core::terminal::TerminalSize;

use crate::task_text::TextReader;
use crate::{Connection, SessionWriter, Subscription};

impl Connection {
    /// Attaches to the terminal of `lead`, which gets `size`. The connection is used up.
    ///
    /// # Errors
    ///
    /// Returns an error if the request cannot be sent. A refusal of the daemon is the first message
    /// of the session.
    pub fn attach_lead(
        self,
        lead: LeadKey,
        size: TerminalSize,
    ) -> anyhow::Result<(Subscription, SessionWriter)> {
        self.type_in(&Request::AttachLead { lead, size })
    }

    /// Reads what was on the screen in the `conversation` with `lead`, or in the last one. The same
    /// holds for the connection as with [`Connection::read_text`].
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Connection::request`] and the error that the daemon answers with, for
    /// example that there is no such conversation.
    pub fn read_lead_log(
        &mut self,
        lead: LeadKey,
        conversation: Option<u32>,
    ) -> anyhow::Result<TextReader<'_>> {
        let request = Request::ReadLeadLog { lead, conversation };
        self.read_pieces(&request, Box::new(|| true))
    }
}
