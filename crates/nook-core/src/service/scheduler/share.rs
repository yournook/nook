//! The end of a task in one project can let a task of another one start, so all of them are looked
//! at each time. The project whose last start is the longest ago is first, so none is left out for
//! good.
//!
//! `max_parallel_total` counts the runs of this daemon, because the event store of a project knows
//! only its own tasks.

use tokio::task::spawn_blocking;

use super::{Running, Scheduler, Short};
use crate::Error;
use crate::records::config::{Config, LoadedConfig, load_project};
use crate::records::hold::Limits;
use crate::records::store::EventStore;
use crate::repository::project::{Project, ProjectName, Registry};
use crate::system::error::describe;

struct Queue {
    project: ProjectName,
    store: EventStore,
    loaded: (Project, LoadedConfig),
    short: Short,
}

impl Running {
    /// `short` is what the machine lacks for the tasks of the project, and which teardowns of
    /// queued tasks are over.
    pub(super) fn limits(&self, config: &Config, short: &Short) -> Limits {
        let used = { self.controls.values() }
            .filter(|it| it.takes_slot)
            .count();
        Limits {
            max_parallel: config.max_parallel,
            max_in_review: config.max_in_review,
            total_reached: config.max_parallel_total.filter(|max| used >= max.get()),
            no_room: short.hold(),
            teardowns_over: short.teardowns_over.clone(),
        }
    }

    pub(super) fn took_turn(&mut self, project: &ProjectName) {
        self.turns.retain(|name| name != project);
        self.turns.push(project.clone());
    }

    /// The lowest turn is the longest ago. `None` if there was none.
    fn last_turn(&self, project: &ProjectName) -> Option<usize> {
        self.turns.iter().position(|name| name == project)
    }
}

impl Scheduler {
    /// A project that cannot be read is logged and its tasks stay queued until
    /// [`start_passed_over`](Self::start_passed_over) can start them.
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

    pub(super) fn start_queued_of_now(&self, project: &ProjectName) {
        if let Err(error) = self.try_start_queued_of(project) {
            log_failure(project, &error);
        }
    }

    /// Fails only if the tasks of `project` could not be started.
    pub(super) fn try_start_queued_of(&self, project: &ProjectName) -> Result<(), Error> {
        self.share_slots(Some(project))
    }

    /// Returns what went wrong with the tasks of `own`. What goes wrong with another project is
    /// logged once until that changes, and the others go on. Each such project is noted in
    /// [`PassedOver`](super::passed_over::PassedOver).
    fn share_slots(&self, own: Option<&ProjectName>) -> Result<(), Error> {
        // Checked first, so that a broken store does not delay the shutdown.
        if self.running().is_none() {
            return Ok(());
        }
        let passed_over = &self.0.passed_over;
        let before = passed_over.count();
        let mut failure = Ok(());
        let mut failed = |project: &ProjectName, error| {
            let is_new = passed_over.add(project, &describe(&error));
            if Some(project) == own {
                failure = Err(error);
            } else if is_new {
                log_failure(project, &error);
            }
        };
        // Read before `running` is locked, because git may take long.
        let mut queues = Vec::new();
        for Project { name, .. } in Registry::load(&self.0.nook)?.projects() {
            // For `own`, it is an error if nobody can tell, and opening its store says so.
            if Some(&name) != own {
                match self.look_for_database(&name) {
                    Some(true) => {}
                    Some(false) => continue,
                    None => {
                        passed_over.add(&name, "nobody can tell whether it has tasks");
                        continue;
                    }
                }
            }
            match self.queue_of(&name) {
                Ok(queue) => queues.extend(queue),
                Err(error) => failed(&name, error),
            }
        }
        if let Some(running) = self.running().as_mut() {
            let looked_at: Vec<_> = queues.iter().map(|queue| queue.project.clone()).collect();
            self.forget_held(running, &looked_at);
            while let Some(next) =
                (0..queues.len()).min_by_key(|&index| running.last_turn(&queues[index].project))
            {
                let Queue {
                    project,
                    store,
                    loaded,
                    short,
                } = &mut queues[next];
                match self.start_one(running, store, project, (loaded, short)) {
                    Ok(true) => continue,
                    Ok(false) => {}
                    Err(error) => failed(project, error),
                }
                queues.remove(next);
            }
        }
        passed_over.forget_until(before);
        failure
    }

    fn queue_of(&self, project: &ProjectName) -> Result<Option<Queue>, Error> {
        let store = self.open_store(project)?;
        if !store.has_queued()? {
            return Ok(None);
        }
        let loaded = load_project(&self.0.nook, project)?;
        let short = self.look_for_queue(&store, &loaded)?;
        Ok(Some(Queue {
            project: project.clone(),
            store,
            loaded,
            short,
        }))
    }

    /// `loaded` is as for [`Running::start`], and `short` as for [`Running::limits`]. If this
    /// fails, the project is noted, and what is left is tried again later.
    pub(super) fn fill(
        &self,
        running: &mut Running,
        store: &mut EventStore,
        project: &ProjectName,
        (loaded, short): (&(Project, LoadedConfig), &Short),
    ) -> Result<(), Error> {
        loop {
            match self.start_one(running, store, project, (loaded, short)) {
                Ok(true) => {}
                Ok(false) => return Ok(()),
                Err(error) => {
                    self.0.passed_over.add(project, &describe(&error));
                    return Err(error);
                }
            }
        }
    }

    fn start_one(
        &self,
        running: &mut Running,
        store: &mut EventStore,
        project: &ProjectName,
        (loaded, short): (&(Project, LoadedConfig), &Short),
    ) -> Result<bool, Error> {
        if running.closing.contains(project) {
            return Ok(false);
        }
        let limits = running.limits(&loaded.1.config, short);
        let next = store.start_next(&limits)?;
        let starts = next.is_some();
        if let Some(task) = next {
            running.start(self, project, task, loaded);
        } else {
            self.note_held(project, store.no_room(&limits)?);
            self.note_teardowns(project, store.held_by_teardown(&limits)?);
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
