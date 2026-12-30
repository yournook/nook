//! Recording the wait for the end of a limit in the event store.

use nook_protocol::event::Event;

use crate::Error;
use crate::records::store::EventStore;
use crate::records::task::{Task, TaskId};

pub use nook_protocol::limit_wait::event::*;

impl EventStore {
    /// Records that Nook does not resume the task `id` by itself, and returns it as it is then.
    ///
    /// # Errors
    ///
    /// Fails, and changes nothing, if the task does not wait for the end of a limit.
    pub(crate) fn decline_resume(&mut self, id: TaskId) -> Result<Task, Error> {
        self.record_checked(id, |task| {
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
