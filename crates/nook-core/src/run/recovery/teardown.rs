//! A teardown that ran when the earlier daemon ended. It goes on in the worktree, where the next
//! teardown of the task would run beside it.
//!
//! Its record can also be old, for example if the worktree stayed because it was locked. So it is
//! looked for only until what it left is recorded.

#[cfg(test)]
mod tests;

use crate::Error;
use crate::records::store::EventStore;
use crate::records::task::Task;
use nook_protocol::event::{Event, ProcessGroupStarted};

/// `None` if a teardown of the task cannot run anymore.
pub(super) fn find(store: &EventStore, task: &Task) -> Result<Option<ProcessGroupStarted>, Error> {
    if task.state.is_closed() {
        return Ok(None);
    }
    let events = store.events(task.id)?.into_iter();
    Ok(last_group(events.map(|recorded| recorded.event)))
}

/// `None` if the run of the last group has ended since, or what it left is recorded.
fn last_group(events: impl Iterator<Item = Event>) -> Option<ProcessGroupStarted> {
    let mut last = None;
    for event in events {
        match event {
            Event::ProcessGroupStarted(group) => last = Some(group),
            Event::StateChanged(change) if change.from.is_active() => last = None,
            Event::ProcessesLeft(_) => last = None,
            _ => {}
        }
    }
    last
}
