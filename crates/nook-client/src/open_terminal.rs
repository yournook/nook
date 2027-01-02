use nook_protocol::open_terminal::TerminalOf;
use nook_protocol::protocol::Request;
use nook_protocol::terminal::TerminalSize;

use crate::{Connection, SessionWriter, Subscription};

impl Connection {
    /// The connection is used up. A refusal of the daemon is the first message of the session.
    pub fn attach_terminal(
        self,
        of: TerminalOf,
        size: TerminalSize,
    ) -> anyhow::Result<(Subscription, SessionWriter)> {
        self.type_in(&Request::AttachTerminal { of, size })
    }
}
