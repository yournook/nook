//! Recording the processes that a step left in the event store.

use std::collections::HashMap;

use nook_protocol::event::Event;

use crate::Error;
use crate::records::store::EventStore;
use crate::records::task::TaskId;

pub use nook_protocol::left::event::*;

impl EventStore {
    /// Records that a step of a task left processes.
    ///
    /// # Errors
    ///
    /// Fails if there is no such task or SQLite fails.
    pub fn record_processes_left(&mut self, id: TaskId, left: ProcessesLeft) -> Result<(), Error> {
        self.record(id, Event::ProcessesLeft(left))
    }

    /// The processes that the steps of each task left, for every task of the project.
    ///
    /// # Errors
    ///
    /// Fails if SQLite fails, or if a stored event cannot be read.
    pub(crate) fn processes_left(&self) -> Result<HashMap<TaskId, Vec<LeftProcess>>, Error> {
        let mut processes: HashMap<_, Vec<_>> = HashMap::new();
        for recorded in self.events_of_kind("processes_left")? {
            if let Event::ProcessesLeft(left) = recorded.event {
                let of_task = processes.entry(recorded.task).or_default();
                of_task.extend(left.processes);
            }
        }
        Ok(processes)
    }
}
