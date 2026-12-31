use nook_protocol::event::from_millis;

use super::{EVENTS_OF_TASK, EventStore, each_event};
use crate::Error;
use crate::records::task::TaskId;
use crate::records::timeline::{Reader, Timeline};

impl EventStore {
    /// An event that cannot be read spoils nothing else.
    pub(crate) fn timeline(&self, id: TaskId) -> Result<Timeline, Error> {
        self.task(id)?;
        let mut reader = Reader::new();
        each_event(
            &self.conn,
            &self.path,
            EVENTS_OF_TASK,
            [id.get()],
            |stored| {
                match stored.read(&self.path) {
                    Ok(recorded) => reader.take(&recorded),
                    Err(error) => {
                        let at = from_millis(stored.recorded_at);
                        reader.miss(&stored.kind, at, &error.to_string());
                    }
                }
                Ok(())
            },
        )?;
        Ok(reader.finish())
    }
}

#[cfg(test)]
mod tests;
