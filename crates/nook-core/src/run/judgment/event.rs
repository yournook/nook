//! Recording the signals in the event store.

use nook_protocol::event::Event;

use crate::Error;
use crate::records::store::EventStore;
use crate::records::task::TaskId;

pub use nook_protocol::judgment::event::*;

impl EventStore {
    pub fn record_signals(&mut self, id: TaskId, found: SignalsFound) -> Result<(), Error> {
        self.record(id, Event::SignalsFound(found))
    }
}

#[cfg(test)]
mod tests;
