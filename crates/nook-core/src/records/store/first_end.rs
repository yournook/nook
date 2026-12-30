//! The first end of a task after an event, also if it runs again by now.

use nook_protocol::event::Event;

use super::{EVENTS_OF_TASK, EventStore, each_event};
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
        each_event(
            &self.conn,
            &self.path,
            EVENTS_OF_TASK,
            [id.get()],
            |stored| {
                if let Ok(recorded) = stored.read(&self.path)
                    && end.is_none()
                    && recorded.seq > seq
                    && let Event::StateChanged(change) = recorded.event
                    && change.to.is_finished()
                {
                    end = Some(recorded.seq);
                }
                Ok(())
            },
        )?;
        match end {
            Some(end) => Ok(self.tasks_after(end)?.remove(&id)),
            None => Ok(Some(now).filter(|now| now.state.is_finished())),
        }
    }
}

#[cfg(test)]
mod tests;
