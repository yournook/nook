//! Taking a [`Way`] for all tasks behind one that was dropped or cleaned.

use super::Scheduler;
use crate::Error;
use crate::behind::{Behind, Planned, Way, ensure_given_up};
use crate::project::{ProjectName, Registry};
use crate::task::TaskId;

impl Scheduler {
    /// Takes `way` for the tasks behind the task `id` in one step, if they are still those that
    /// the user has `seen`, and starts what may start then. Otherwise nothing is changed, and
    /// the tasks are returned as they are, to be shown.
    ///
    /// Nothing is changed either without a `way`, or if the user has seen nothing yet. With a
    /// way, that tells whether it can be taken.
    ///
    /// # Errors
    ///
    /// Fails if there is no such project or task, if the task was neither dropped nor cleaned,
    /// and with every reason why one of the tasks behind it cannot be changed. Nothing is
    /// changed then.
    pub async fn plan_behind(
        &self,
        project: ProjectName,
        id: TaskId,
        way: Option<Way>,
        seen: Option<Behind>,
    ) -> Result<Planned, Error> {
        self.blocking(move |this| {
            Registry::load(&this.0.nook)?.find_by_name(&project)?;
            let mut store = this.open_store(&project)?;
            let mut now = (Behind::default(), Vec::new());
            let mut is_taken = false;
            store.change_all(|tasks| {
                ensure_given_up(tasks.get(&id).ok_or(Error::TaskNotFound { id })?)?;
                let behind = Behind::of(id, tasks.values());
                let titles = behind.all().map(|task| tasks[&task].title()).collect();
                let is_known = seen.as_ref().is_none_or(|seen| *seen == behind);
                let events = match way.filter(|_| is_known) {
                    Some(way) => behind.events(id, way, tasks)?,
                    None => Vec::new(),
                };
                now = (behind, titles);
                is_taken = way.is_some() && is_known && seen.is_some();
                Ok(if is_taken { events } else { Vec::new() })
            })?;
            let (behind, titles) = now;
            let Some(way) = way.filter(|_| is_taken) else {
                return Ok(Planned::Shown(behind, titles));
            };
            // The daemon looks for what is left of a closed task.
            this.after_closing(&project, way == Way::DropAll);
            // The change is recorded, so the request did not fail, whatever is read now.
            let read = |task| store.task(task).ok().map(Into::into);
            let changed = behind.changed_by(way).into_iter().filter_map(read);
            Ok(Planned::Changed(changed.collect()))
        })
        .await
    }
}

#[cfg(test)]
mod tests;
