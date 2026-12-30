//! What a lead does with a task by itself is refused here, in the transaction that would record it, if
//! the task is not anymore as the lead has seen it, or if leads have acted on it often enough. So
//! nothing can come between the look, the count, and the step.

use std::path::Path;

use rusqlite::Connection;

use super::{EVENTS_OF_TASK, EventStore, read_events};
use crate::Error;
use crate::cause::small::STEPS_PER_TASK;
use crate::event::{Event, LeadActed, RecordedEvent};
use crate::task::TaskId;

/// Fails if one of `events`, which are about to be recorded for the task `id`, is what a lead does and
/// may not do now.
pub(super) fn ensure_may_act(
    conn: &Connection,
    path: &Path,
    id: TaskId,
    events: &[Event],
) -> Result<(), Error> {
    let Some(acted) = events.iter().find_map(by_lead) else {
        return Ok(());
    };
    let before = read_events(conn, path, EVENTS_OF_TASK, [id])?;
    if before.last().map(|it| it.seq) != Some(acted.seen) {
        return Err(has_moved(id));
    }
    let had = { before.iter() }.filter_map(|it| by_lead(&it.event)?.step);
    if acted.step.is_some() && had.count() >= STEPS_PER_TASK {
        return Err(Error::other(format!(
            "leads have acted on task {id} {STEPS_PER_TASK} times already, so it is for the person"
        )));
    }
    Ok(())
}

/// Tells a lead that something happened to the task `id` since it looked at it.
pub(crate) fn has_moved(id: TaskId) -> Error {
    Error::other(format!(
        "something happened to task {id} since you read it, so nothing was done; read it again"
    ))
}

fn by_lead(event: &Event) -> Option<&LeadActed> {
    match event {
        Event::LeadActed(acted) => Some(acted),
        _ => None,
    }
}

impl EventStore {
    /// Everything that leads did by themselves with the tasks of the project, the first one first.
    pub(crate) fn acts_of_leads(&self) -> Result<Vec<(RecordedEvent, LeadActed)>, Error> {
        let acts = self.events_of_kind("lead_acted")?.into_iter();
        let acts = acts.filter_map(|it| by_lead(&it.event).cloned().map(|acted| (it, acted)));
        Ok(acts.collect())
    }
}

#[cfg(test)]
mod tests;
