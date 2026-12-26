//! Taking a [`Way`] for all tasks behind one that was dropped or cleaned.

use std::collections::BTreeSet;
use std::path::Path;

use super::Scheduler;
use crate::Error;
use crate::behind::{Behind, Planned, Way, ensure_given_up};
use crate::lock::ProjectLock;
use crate::project::{ProjectName, Registry};
use crate::store::EventStore;
use crate::task::{Task, TaskId};
use crate::worktree::has_worktree_to_drop;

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
            let registry = Registry::load(&this.0.nook)?;
            let repo = &registry.find_by_name(&project)?.git_dir;
            let mut store = this.open_store(&project)?;
            let (_lock, without_worktree) = if way == Some(Way::DropAll) {
                this.without_worktree(&project, repo, &store, id)?
            } else {
                (None, BTreeSet::new())
            };
            let has_worktree =
                |task: &Task| !task.never_ran() && !without_worktree.contains(&task.id);
            let mut now = (Behind::default(), Vec::new());
            let mut is_taken = false;
            store.change_all(|tasks| {
                ensure_given_up(tasks.get(&id).ok_or(Error::TaskNotFound { id })?)?;
                let behind = Behind::of(id, tasks.values());
                let titles = behind.all().map(|task| tasks[&task].title()).collect();
                let is_known = seen.as_ref().is_none_or(|seen| *seen == behind);
                let events = match way.filter(|_| is_known) {
                    Some(way) => behind.events(id, way, tasks, has_worktree)?,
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

    /// Those behind the task `id` that were to run before and have no worktree, for example
    /// because they were dropped and retried since. As long as the lock is held that comes with
    /// them, none gets one. It is not taken if there is nothing to look for.
    fn without_worktree(
        &self,
        project: &ProjectName,
        repo: &Path,
        store: &EventStore,
        id: TaskId,
    ) -> Result<(Option<ProjectLock>, BTreeSet<TaskId>), Error> {
        let mut without = BTreeSet::new();
        let behind = Behind::of(id, &store.tasks()?);
        let again = behind.all().map(|task| store.task(task));
        let mut again = again.collect::<Result<Vec<_>, _>>()?;
        again.retain(|task| !task.never_ran());
        if again.is_empty() {
            return Ok((None, without));
        }
        let lock = ProjectLock::acquire(&self.0.nook.project_lock(project))?;
        for task in again {
            if !has_worktree_to_drop(store, repo, &task)? {
                without.insert(task.id);
            }
        }
        Ok((Some(lock), without))
    }
}

#[cfg(test)]
mod tests;
