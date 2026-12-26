//! Taking a [`Way`] for all tasks behind one that was dropped or cleaned.

use std::collections::BTreeMap;
use std::path::Path;
use std::thread::sleep;
use std::time::{Duration, Instant};

use super::Scheduler;
use crate::Error;
use crate::behind::{Behind, Planned, Way, ensure_given_up};
use crate::lock::ProjectLock;
use crate::project::{ProjectName, Registry};
use crate::store::EventStore;
use crate::task::{Task, TaskId};
use crate::worktree::{HAS_WORKTREE, why_drop_by_itself};

/// How long the user waits for the lock of the project. Nook often has it for a moment, for example
/// to make a worktree, or to look for what a task left that was just dropped.
const PATIENCE: Duration = Duration::from_secs(3);

/// How often is looked whether the lock is free.
const POLL: Duration = Duration::from_millis(20);

/// Why each task that was looked at cannot be dropped with the others, or `None` if it can.
type Looked = BTreeMap<TaskId, Option<String>>;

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
    /// and with every reason why one of the tasks behind it cannot be changed. Also fails if a
    /// worktree has to be looked for while another task is being closed. Nothing is changed then.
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
            let (_lock, looked) = if way == Some(Way::DropAll) {
                this.look_for_worktrees(&project, repo, &store, id)?
            } else {
                (None, BTreeMap::new())
            };
            let why_drop_by_itself = |task: &Task| match looked.get(&task.id) {
                _ if task.never_ran() => None,
                Some(why) => why.clone(),
                // It came since.
                None => Some(HAS_WORKTREE.to_owned()),
            };
            let mut now = (Behind::default(), Vec::new());
            let mut is_taken = false;
            store.change_all(|tasks| {
                ensure_given_up(tasks.get(&id).ok_or(Error::TaskNotFound { id })?)?;
                let behind = Behind::of(id, tasks.values());
                let titles = behind.all().map(|task| tasks[&task].title()).collect();
                let is_known = seen.as_ref().is_none_or(|seen| *seen == behind);
                let events = match way.filter(|_| is_known) {
                    Some(way) => behind.events(id, way, tasks, why_drop_by_itself)?,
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

    /// Of those behind the task `id` that were to run before, why each cannot be dropped with the
    /// others, or `None` if it has no worktree, for example because it was dropped and retried
    /// since. As long as the lock is held that comes with them, none gets one. It is not taken if
    /// there is nothing to look for.
    ///
    /// # Errors
    ///
    /// Fails if somebody else has the lock for longer than a moment. A teardown can hold it for
    /// longer than the client waits, and the tasks would be dropped after the user was told that it
    /// failed.
    fn look_for_worktrees(
        &self,
        project: &ProjectName,
        repo: &Path,
        store: &EventStore,
        id: TaskId,
    ) -> Result<(Option<ProjectLock>, Looked), Error> {
        let behind = Behind::of(id, &store.tasks()?);
        let again = behind.all().map(|task| store.task(task));
        let mut again = again.collect::<Result<Vec<_>, _>>()?;
        again.retain(|task| !task.never_ran());
        if again.is_empty() {
            return Ok((None, BTreeMap::new()));
        }
        let path = self.0.nook.project_lock(project);
        let deadline = Instant::now() + PATIENCE;
        let lock = loop {
            match ProjectLock::try_acquire(&path)? {
                Some(lock) => break lock,
                None if Instant::now() < deadline => sleep(POLL),
                None => return Err(self.busy(project)),
            }
        };
        let looked = again.iter().map(|task| {
            let why = why_drop_by_itself(store, repo, task)?;
            Ok((task.id, why))
        });
        Ok((Some(lock), looked.collect::<Result<_, Error>>()?))
    }

    /// The error for a request that needs the lock of `project` while somebody else has it.
    fn busy(&self, project: &ProjectName) -> Error {
        let running = self.running();
        let is_closing = { running.as_ref() }.is_some_and(|it| it.closing.contains(project));
        Error::other(if is_closing {
            "nothing was changed, because another task is being closed, which takes as long as its \
             teardown; try again after that"
        } else {
            "nothing was changed, because Nook is at work on the branches and worktrees of this \
             project; try again in a moment"
        })
    }
}

#[cfg(test)]
mod tests;
