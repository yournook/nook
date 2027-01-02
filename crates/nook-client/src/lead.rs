use nook_protocol::lead::LeadOf;
use nook_protocol::protocol::Request;
use nook_protocol::terminal::TerminalSize;

use crate::{Connection, SessionWriter, Subscription};

impl Connection {
    /// The connection is used up. A refusal of the daemon is the first message of the session.
    pub fn attach_lead(
        self,
        of: LeadOf,
        size: TerminalSize,
    ) -> anyhow::Result<(Subscription, SessionWriter)> {
        self.type_in(&Request::AttachLead {
            of,
            size,
            place: None,
        })
    }
}
