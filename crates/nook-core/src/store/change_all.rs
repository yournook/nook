//! Changing several tasks in one transaction.

use std::collections::BTreeMap;

use super::EventStore;
use crate::Error;
use crate::event::Event;
use crate::task::{Task, TaskId};

impl EventStore {
    /// Records the events that `decide` returns for tasks that wait to start, all of them or
    /// none, with what each means for the others. `decide` is given the tasks as they are, and
    /// nothing can change them before its events are recorded. Without any, nothing is.
    ///
    /// None of the events can make a task active, because that is not checked here.
    ///
    /// # Errors
    ///
    /// Returns the error of `decide`, and [`Error::EventStore`] if SQLite fails.
    pub(crate) fn change_all(
        &mut self,
        decide: impl FnOnce(&BTreeMap<TaskId, Task>) -> Result<Vec<(TaskId, Event)>, Error>,
    ) -> Result<(), Error> {
        let mut attempt = self.attempt()?;
        let events = decide(attempt.tasks())?;
        if events.is_empty() {
            return Ok(());
        }
        attempt.add(events)?;
        attempt.record()
    }
}

#[cfg(test)]
mod tests;
