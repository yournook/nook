//! Talking with the lead of a project.

use nook_protocol::project::ProjectName;
use nook_protocol::protocol::Request;
use nook_protocol::terminal::TerminalSize;

use crate::{Connection, SessionWriter, Subscription};

impl Connection {
    /// Attaches to the terminal of the lead of `project`, which gets `size`. The connection is used up.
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
}
