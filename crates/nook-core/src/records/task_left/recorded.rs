//! A step that left something that Nook could not find has recorded an empty list. Nothing that is
//! found out later says what still needs the temporary files then. Only a start of the computer
//! ends whatever it was, so each step records the boot in which it starts.

use nook_protocol::event::{Event, LeftProcess};

use crate::Error;
use crate::records::store::EventStore;
use crate::records::task::{Task, TaskId};
use crate::system::boot::boot_id;
use crate::system::left::stop::Owner;

#[derive(Debug, Default)]
pub(crate) struct RecordedLeft {
    pub(crate) processes: Vec<LeftProcess>,
    /// The boots in which a step left something that Nook cannot name. `None` is one that is not
    /// recorded.
    unknown_in: Vec<Option<String>>,
}

impl RecordedLeft {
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

    /// Whether something that nobody can name may still run in this boot.
    pub(crate) fn has_unknown_in_this_boot(&self) -> Result<bool, Error> {
        if self.unknown_in.is_empty() {
            return Ok(false);
        }
        let this = boot_id().map_err(|error| Error::failed("could not read the boot ID", error))?;
        Ok(self.is_unknown_in(&this))
    }

    pub(crate) async fn may_still_run(self, task: &Task) -> Result<bool, Error> {
        if self.processes.is_empty() && self.unknown_in.is_empty() {
            return Ok(false);
        }
        if self.has_unknown_in_this_boot()? {
            return Ok(true);
        }
        // Where a process works does not matter.
        let dir = &task.worktree;
        let runs = Owner::new(Some(task.id), dir, dir, self.processes)
            .has_any()
            .await;
        runs.map_err(|error| Error::failed("could not list what runs", error))
    }

    fn is_unknown_in(&self, this: &str) -> bool {
        let mut boots = self.unknown_in.iter();
        boots.any(|boot| boot.as_ref().is_none_or(|boot| boot == this))
    }
}

#[cfg(test)]
mod tests;
