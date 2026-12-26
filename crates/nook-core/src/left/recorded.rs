//! What the steps of a task or a trial have left according to its records, and whether they can
//! have left something that nobody can name.
//!
//! A step that left something that Nook could not find has recorded an empty list. That does not
//! say what still needs the temporary files, and nothing that is found out later says it either.
//! Only a start of the computer ends whatever it was. Each step records the boot in which it
//! starts, so the records say in which one it left something.

use crate::Error;
use crate::event::{Event, LeftProcess};
use crate::recovery::boot_id;
use crate::store::EventStore;
use crate::task::TaskId;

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
mod tests {
    use super::*;
    use crate::event::{ProcessGroupStarted, ProcessesLeft};

    fn started_in(boot: &str) -> Event {
        Event::ProcessGroupStarted(ProcessGroupStarted {
            pgid: 1,
            boot_id: boot.to_owned(),
            beside: None,
            leader_started: None,
            beside_started: None,
            mark: None,
            beside_mark: None,
        })
    }

    fn left(started: &[Option<&str>]) -> Event {
        let process = |started: Option<&str>| LeftProcess {
            pid: 4321,
            command: "server".to_owned(),
            started: started.map(str::to_owned),
        };
        Event::ProcessesLeft(ProcessesLeft {
            step: "agent".to_owned(),
            processes: started.iter().copied().map(process).collect(),
        })
    }

    #[test]
    fn what_a_step_left_is_unknown_until_the_boot_of_that_step_is_over() {
        let (named, unnamed) = (Some("today"), None);
        let cases = [
            (vec![], false),
            (vec![started_in("now")], false),
            (vec![started_in("now"), left(&[named, named])], false),
            (vec![started_in("now"), left(&[])], true),
            (vec![started_in("now"), left(&[named, unnamed])], true),
            (vec![started_in("before"), left(&[])], false),
            // Nobody knows when it was.
            (vec![left(&[])], true),
            // What a later step says is only about that step.
            (
                vec![
                    started_in("now"),
                    left(&[]),
                    started_in("now"),
                    left(&[named]),
                ],
                true,
            ),
            (
                vec![
                    started_in("before"),
                    left(&[]),
                    started_in("now"),
                    left(&[named]),
                ],
                false,
            ),
            (
                vec![
                    started_in("before"),
                    left(&[named]),
                    started_in("now"),
                    left(&[]),
                ],
                true,
            ),
        ];
        for (events, is_unknown) in cases {
            let shown = format!("{events:?}");
            let found = RecordedLeft::in_events(events.into_iter());
            assert_eq!(found.is_unknown_in("now"), is_unknown, "{shown}");
        }
    }
}
