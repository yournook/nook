use nook_protocol::event::Event;

use crate::Error;
use crate::records::store::EventStore;
use crate::records::task::{Seen, Task};

pub use nook_protocol::limit_wait::event::*;

impl EventStore {
    pub(crate) fn decline_resume(&mut self, seen: impl Into<Seen>) -> Result<Task, Error> {
        let seen = seen.into();
        let id = seen.task;
        self.record_checked(id, |task| {
            seen.ensure_still(task)?;
            if task.can_decline_resume() {
                return Ok(Some(Event::ResumeDeclined(ResumeDeclined {})));
            }
            let state = task.state;
            Err(Error::other(if state.is_finished() {
                format!(
                    "task {id} is {state} and does not wait for the end of a usage limit, so \
                     nothing was changed"
                )
            } else if state.is_pending() {
                format!(
                    "task {id} is {state} and starts when it is its turn, so nothing was changed; \
                     `nook task drop {id}` cancels it"
                )
            } else {
                format!(
                    "task {id} has started already and is {state}; `nook task stop {id}` stops it"
                )
            }))
        })
    }
}
