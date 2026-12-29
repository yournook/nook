//! Talking with the lead of a project, and reading what was said.

use nook_core::project::ProjectName;
use nook_core::protocol::Request;
use nook_core::terminal::TerminalSize;

use crate::task_text::TextReader;
use crate::{Connection, SessionWriter, Subscription};

impl Connection {
    /// Attaches to the terminal of the lead of `project`, which gets `size`. The connection is used
    /// up.
    ///
    /// # Errors
    ///
    /// Returns an error if the request cannot be sent. A refusal of the daemon is the first message
    /// of the session.
    pub fn attach_lead(
        self,
        project: ProjectName,
        size: TerminalSize,
    ) -> anyhow::Result<(Subscription, SessionWriter)> {
        self.type_in(&Request::AttachLead { project, size })
    }

    /// Reads what was on the screen in the `conversation` with the lead of `project`, or in the last
    /// one. The same holds for the connection as with [`Connection::read_text`].
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Connection::request`] and the error that the daemon answers with, for
    /// example that there is no such conversation.
    pub fn read_lead_log(
        &mut self,
        project: ProjectName,
        conversation: Option<u32>,
    ) -> anyhow::Result<TextReader<'_>> {
        let request = Request::ReadLeadLog {
            project,
            conversation,
        };
        self.read_pieces(&request, Box::new(|| true))
    }
}
