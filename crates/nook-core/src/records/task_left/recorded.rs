//! What the steps of a task or a trial have left according to its records, and whether they can
//! have left something that nobody can name.
//!
//! A step that left something that Nook could not find has recorded an empty list. That does not
//! say what still needs the temporary files, and nothing that is found out later says it either.
//! Only a start of the computer ends whatever it was. Each step records the boot in which it
//! starts, so the records say in which one it left something.

use nook_protocol::event::{Event, LeftProcess};

use crate::Error;
use crate::records::store::EventStore;
use crate::records::task::{Task, TaskId};
use crate::system::boot::boot_id;
use crate::system::left::stop::Owner;

#[derive(Debug, Default)]
pub(crate) struct RecordedLeft {
    pub(crate) processes: Vec<LeftProcess>,
    /// The boots in which a step left something that cannot be told from other processes. `None` is
    /// one that is not recorded.
    unknown_in: Vec<Option<String>>,
}

impl RecordedLeft {
    /// What the steps of task `id` left.
    ///
    /// # Errors
    ///
    /// Fails as [`EventStore::events`] does.
    pub(crate) fn of_task(store: &EventStore, id: TaskId) -> Result<Self, Error> {
        let events = store.events(id)?.into_iter();
        Ok(Self::in_events(events.map(|recorded| recorded.event)))
    }

    fn in_events(events: impl Iterator<Item = Event>) -> Self {
        let mut found = Self::default();
        let mut boot = None;
        for event in events {
            match event {
                Event::ProcessGroupStarted(started) => boot = Some(started.boot_id),
                Event::ProcessesLeft(left) => {
                    // One without it may be another program, see `LeftProcess::started`.
                    let is_known = |process: &LeftProcess| process.started.is_some();
                    if left.processes.is_empty() || !left.processes.iter().all(is_known) {
                        found.unknown_in.push(boot.clone());
                    }
                    found.processes.extend(left.processes);
                }
                _ => {}
            }
        }
        found
    }

    /// The current boot if something can still run that a step left and that nobody can name.
    ///
    /// # Errors
    ///
    /// Fails if there is such a step and the boot ID cannot be read.
    pub(crate) fn unknown_in_this_boot(&self) -> Result<Option<String>, Error> {
        if self.unknown_in.is_empty() {
            return Ok(None);
        }
        Ok(Some(this_boot()?).filter(|this| self.is_unknown_in(this)))
    }

    /// Whether something of this may still run. It was left by the steps of `task`.
    ///
    /// # Errors
    ///
    /// Fails if the boot ID or the list of what runs cannot be read.
    pub(crate) async fn may_still_run(self, task: &Task) -> Result<bool, Error> {
        if self.processes.is_empty() && self.unknown_in.is_empty() {
            return Ok(false);
        }
        if self.unknown_in_this_boot()?.is_some() {
            return Ok(true);
        }
        // Where a process works does not matter here.
        let (whose, dir) = (task.id.into(), &task.worktree);
        let runs = Owner::new(whose, dir, dir, self.processes).has_any().await;
        runs.map_err(|error| Error::failed("could not list what runs", error))
    }

    fn is_unknown_in(&self, this: &str) -> bool {
        let mut boots = self.unknown_in.iter();
        boots.any(|boot| boot.as_ref().is_none_or(|boot| boot == this))
    }
}

/// The ID of the current boot of the computer.
pub(crate) fn this_boot() -> Result<String, Error> {
    boot_id().map_err(|error| Error::failed("could not read the boot ID", error))
}

#[cfg(test)]
mod tests;
