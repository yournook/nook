//! The first end of a task after an event, also if it runs again by now.

use std::collections::BTreeSet;

use nook_protocol::event::Event;

use super::{EVENTS_OF_TASK, EventStore, Folded, StoredEvent, each_event};
use crate::Error;
use crate::records::task::{Task, TaskId};

impl EventStore {
    /// The task `id` as it was when it ended for the first time after the event `seq`, or `None`
    /// if it has not ended since. If the event of an end cannot be read, it is the next one that can,
    /// or the task as it is now. The task must not have ended before `seq`.
    ///
    /// # Errors
    ///
    /// Fails if there is no such task or SQLite fails.
    pub(crate) fn first_end(&self, id: TaskId, seq: u64) -> Result<Option<Task>, Error> {
        let now = self.task(id)?;
        let mut end = None;
        // What another task is matters for one that has ended only if it has the changes of that.
        let mut earlier = BTreeSet::new();
        let mut events = self.stored_events(id)?;
        for stored in &events {
            match stored.read(&self.path).map(|recorded| recorded.event) {
                Ok(Event::ChangesTaken(taken)) => earlier.extend(taken.of.iter().map(|it| it.task)),
                Ok(Event::StateChanged(change)) if stored.seq > seq && change.to.is_finished() => {
                    end = Some(stored.seq);
                    break;
                }
                _ => {}
            }
        }
        let Some(end) = end else {
            return Ok(Some(now).filter(|now| now.state.is_finished()));
        };
        for other in earlier.into_iter().filter(|&other| other != id) {
            events.extend(self.stored_events(other)?);
        }
        events.retain(|stored| stored.seq <= end);
        events.sort_by_key(|stored| stored.seq);
        let mut folded = Folded::default();
        for stored in &events {
            folded.take(stored, &self.path);
        }
        Ok(folded.tasks.remove(&id))
    }

    fn stored_events(&self, id: TaskId) -> Result<Vec<StoredEvent>, Error> {
        let mut events = Vec::new();
        each_event(
            &self.conn,
            &self.path,
            EVENTS_OF_TASK,
            [id.get()],
            |stored| {
                events.push(stored);
                Ok(())
            },
        )?;
        Ok(events)
    }
}

#[cfg(test)]
mod tests;
