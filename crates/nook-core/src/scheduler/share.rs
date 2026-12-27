//! Starting queued tasks, and sharing the slots among the projects.
//!
//! `max_parallel_total` in `~/.nook/nook.toml` limits the tasks that run over all projects. The
//! end of a task in one project can therefore let a task of another one start, so all of them
//! are looked at each time. They take turns: the project whose last start is the longest ago is
//! first, so none is left out for good, however many tasks wait in the others.
//!
//! The total counts the runs of this daemon, because the event store of a project knows only
//! its own tasks. Nothing else starts tasks, and those of an earlier daemon have ended.

use std::collections::BTreeSet;

use tokio::task::spawn_blocking;

use super::{Running, Scheduler, Short};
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
    short: Short,
}

impl Running {
    /// The limits of a project with `config`, as they are at the moment. `short` is what the
    /// machine lacks for its tasks. Which tasks no rule drops is only for the queue, see
    /// [`Scheduler::limits_of_queue`].
    pub(super) fn limits(&self, config: &Config, short: &Short) -> Limits {
        let used = { self.controls.values() }
            .filter(|it| it.takes_slot)
            .count();
        Limits {
            max_parallel: config.max_parallel,
            max_in_review: config.max_in_review,
            total_reached: config.max_parallel_total.filter(|max| used >= max.get()),
            no_room: short.hold(),
            no_rule: BTreeSet::new(),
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
    /// project that cannot be read is logged and its tasks stay queued until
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
    /// project is logged once until that changes, and the others go on. Each project with which
    /// something went wrong is noted in [`PassedOver`](super::passed_over::PassedOver).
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
                        // The look has logged why.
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

    /// The queued tasks of `project`, or `None` if there are none.
    fn queue_of(&self, project: &ProjectName) -> Result<Option<Queue>, Error> {
        let store = self.open_store(project)?;
        if !store.has_queued()? {
            return Ok(None);
        }
        let loaded = load_project(&self.0.nook, project)?;
        let short = self.measure(&loaded.0, &loaded.1.config);
        Ok(Some(Queue {
            project: project.clone(),
            store,
            loaded,
            short,
        }))
    }

    /// Starts the queued tasks of `project` alone until something holds back all that are
    /// left. `loaded` is as for [`Running::start`], and `short` as for [`Running::limits`].
    /// If this fails, the project is noted, and what is left is tried again later.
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

    /// What holds back the queued tasks of `project`, for which the rest is as for
    /// [`Running::limits`].
    pub(super) fn limits_of_queue(
        &self,
        running: &Running,
        project: &ProjectName,
        config: &Config,
        short: &Short,
    ) -> Limits {
        Limits {
            no_rule: self.without_a_rule(project),
            ..running.limits(config, short)
        }
    }

    /// Starts the next queued task of `project`, and returns whether one could start.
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
        let limits = self.limits_of_queue(running, project, &loaded.1.config, short);
        let next = store.start_next(&limits)?;
        let starts = next.is_some();
        match next {
            Some(task) => running.start(self, project, task, loaded),
            None => self.note_held(project, store.no_room(&limits)?),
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
