//! Starting queued tasks, and sharing the slots among the projects.
//!
//! `max_parallel_total` in `~/.nook/nook.toml` limits the tasks that run over all projects. The
//! end of a task in one project can therefore let a task of another one start, so all of them
//! are looked at each time. They take turns: the project whose last start is the longest ago is
//! first, so none is left out for good, however many tasks wait in the others.
//!
//! The total counts the runs of this daemon, because the event store of a project knows only
//! its own tasks. Nothing else starts tasks, and those of an earlier daemon have ended.

use tokio::task::spawn_blocking;

use super::{Running, Scheduler};
use crate::Error;
use crate::config::{Config, LoadedConfig, load_project};
use crate::error::describe;
use crate::hold::Limits;
use crate::project::{Project, ProjectName, Registry};
use crate::store::EventStore;

/// A project with queued tasks, and what is needed to start them.
struct Queue {
    project: ProjectName,
    store: EventStore,
    loaded: (Project, LoadedConfig),
}

impl Running {
    /// The limits of a project with `config`, as they are at the moment.
    pub(super) fn limits(&self, config: &Config) -> Limits {
        let used = { self.controls.values() }
            .filter(|it| it.takes_slot)
            .count();
        Limits {
            max_parallel: config.max_parallel,
            max_in_review: config.max_in_review,
            total_reached: config.max_parallel_total.filter(|max| used >= max.get()),
        }
    }

    /// Lets the other projects start a task before `project` starts another one.
    pub(super) fn took_turn(&mut self, project: &ProjectName) {
        self.turns.retain(|name| name != project);
        self.turns.push(project.clone());
    }

    /// When the last turn of `project` was, compared to the others. The lowest is the longest
    /// ago, or there was none.
    fn last_turn(&self, project: &ProjectName) -> Option<usize> {
        self.turns.iter().position(|name| name == project)
    }
}

impl Scheduler {
    /// Starts the queued tasks of every project, as far as nothing holds them back. A
    /// project that cannot be read is logged and its tasks stay queued.
    pub(crate) async fn start_queued(&self) {
        let this = self.clone();
        // A panic is already reported by the panic hook.
        let _ = spawn_blocking(move || {
            if let Err(error) = this.share_slots(None) {
                tracing::error!(error = describe(&error), "could not start the queued tasks");
            }
        })
        .await;
    }

    /// Starts what may start after something has changed in `project`, or logs why not.
    pub(super) fn start_queued_of_now(&self, project: &ProjectName) {
        if let Err(error) = self.try_start_queued_of(project) {
            log_failure(project, &error);
        }
    }

    /// Starts what may start after something has changed in `project`. Fails only if the
    /// tasks of that one could not be started.
    pub(super) fn try_start_queued_of(&self, project: &ProjectName) -> Result<(), Error> {
        self.share_slots(Some(project))
    }

    /// Starts the queued tasks of every project in turn until something holds back all that
    /// are left. Returns what went wrong with those of `own`. What goes wrong with another
    /// project is logged, and the others go on.
    fn share_slots(&self, own: Option<&ProjectName>) -> Result<(), Error> {
        // Checked first, so that a broken store does not delay the shutdown.
        if self.running().is_none() {
            return Ok(());
        }
        let mut failure = Ok(());
        let mut failed = |project: &ProjectName, error| {
            if Some(project) == own {
                failure = Err(error);
            } else {
                log_failure(project, &error);
            }
        };
        // Read before `running` is locked, because git may take long.
        let mut queues = Vec::new();
        for Project { name, .. } in Registry::load(&self.0.nook)?.projects() {
            // That of `own` is there, or it is an error that it is not.
            if Some(&name) != own && !self.0.nook.database(&name).exists() {
                continue;
            }
            match self.queue_of(&name) {
                Ok(queue) => queues.extend(queue),
                Err(error) => failed(&name, error),
            }
        }
        if let Some(running) = self.running().as_mut() {
            while let Some(next) =
                (0..queues.len()).min_by_key(|&index| running.last_turn(&queues[index].project))
            {
                let Queue {
                    project,
                    store,
                    loaded,
                } = &mut queues[next];
                match self.start_one(running, store, project, loaded) {
                    Ok(true) => continue,
                    Ok(false) => {}
                    Err(error) => failed(project, error),
                }
                queues.remove(next);
            }
        }
        failure
    }

    /// The queued tasks of `project`, or `None` if there are none.
    fn queue_of(&self, project: &ProjectName) -> Result<Option<Queue>, Error> {
        let store = self.open_store(project)?;
        if !store.has_queued()? {
            return Ok(None);
        }
        Ok(Some(Queue {
            project: project.clone(),
            store,
            loaded: load_project(&self.0.nook, project)?,
        }))
    }

    /// Starts the queued tasks of `project` alone until something holds back all that are
    /// left. `loaded` is as for [`Running::start`].
    pub(super) fn fill(
        &self,
        running: &mut Running,
        store: &mut EventStore,
        project: &ProjectName,
        loaded: &(Project, LoadedConfig),
    ) -> Result<(), Error> {
        while self.start_one(running, store, project, loaded)? {}
        Ok(())
    }

    /// Starts the next queued task of `project`, and returns whether one could start.
    fn start_one(
        &self,
        running: &mut Running,
        store: &mut EventStore,
        project: &ProjectName,
        loaded: &(Project, LoadedConfig),
    ) -> Result<bool, Error> {
        if running.closing.contains(project) {
            return Ok(false);
        }
        let next = store.start_next(&running.limits(&loaded.1.config))?;
        let starts = next.is_some();
        if let Some(task) = next {
            running.start(self, project, task, loaded);
        }
        Ok(starts)
    }
}

fn log_failure(project: &ProjectName, error: &Error) {
    tracing::error!(
        project = project.as_str(),
        error = describe(error),
        "could not start the queued tasks of the project"
    );
}

#[cfg(test)]
mod tests;
