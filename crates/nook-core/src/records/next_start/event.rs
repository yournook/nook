//! Recording a start that did not come about in the event store.

use nook_protocol::event::Event;

use crate::Error;
use crate::records::next_start::NextStart;
use crate::records::store::EventStore;
use crate::records::task::TaskId;

pub use nook_protocol::next_start::event::*;

impl EventStore {
    /// Records that Nook could not start a task as `planned`, unless that is not its plan
    /// anymore, or is recorded already.
    pub(crate) fn record_start_failed(
        &mut self,
        id: TaskId,
        planned: NextStart,
        detail: String,
    ) -> Result<(), Error> {
        let failed = StartFailed {
            why: planned.why,
            detail,
        };
        self.record_if(id, vec![Event::StartFailed(failed.clone())], |task| {
            task.planned_start() == Some(planned) && task.start_failed.as_ref() != Some(&failed)
        })
    }
}
