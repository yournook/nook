//! Going on with the tasks of an earlier daemon once the system says what still runs of them, see
//! [`crate::recovery::unsaid`].
//!
//! Until then, such a task is active as it was. It keeps its slot, no other run of it can start, and a
//! person can stop it like any other. If this daemon is killed first, nothing is recorded, and the next
//! one finds the task as this one did. If somebody stops the daemon in order, that is a stop of the task
//! too, as of each one that is active then, and the next daemon records it.

use std::collections::HashMap;
use std::sync::Arc;

use tokio::runtime::Handle;
use tokio::sync::oneshot;

use super::Scheduler;
use crate::Error;
use crate::config::load_project;
use crate::error::describe;
use crate::interruption::Interruption;
use crate::project::ProjectName;
use crate::recovery::unsaid::{OpenTask, Unsaid};
use crate::task::{Task, TaskId, TaskState};

const FAILURE: &str = "could not record what becomes of a task left active by an earlier daemon";

impl Scheduler {
    /// Takes over what the system has not `said` yet, and returns what looks at it again until that is
    /// known. Each task then goes on as after the start of the daemon.
    ///
    /// Has to come before anything else starts, so that the tasks keep their slots, and before a client
    /// is served, who could not stop them.
    pub(crate) fn look_again(&self, unsaid: Unsaid) -> impl Future<Output = ()> + Send + use<> {
        let (mut stops, mut waiting) = (HashMap::new(), HashMap::new());
        if let Some(running) = self.running().as_mut() {
            for OpenTask { project, task, .. } in unsaid.tasks() {
                // Nothing runs that has a terminal, so whoever attaches finds that it has ended.
                let (interruption, _) = running.control(self, project, task);
                let (known, is_known) = oneshot::channel();
                let settles = self.clone().settle_once(is_known, interruption.clone());
                running.tasks.spawn(settles);
                let key = (project.clone(), task.id);
                stops.insert(key.clone(), interruption);
                waiting.insert(key, known);
            }
        }
        let looks = move |this: &Self| {
            let is_stopped = |project: &ProjectName, id: TaskId| {
                let stop = stops.get(&(project.clone(), id));
                stop.is_some_and(Interruption::is_requested)
            };
            let settle = |open: OpenTask| {
                if let Some(known) = waiting.remove(&(open.project.clone(), open.task.id)) {
                    // Nobody waits for it anymore if the daemon stops.
                    let _ = known.send(open);
                }
            };
            Handle::current().block_on(async {
                tokio::select! {
                    biased;
                    // The daemon would not end before this thread does.
                    () = this.0.supervisor.stopping() => {}
                    () = unsaid.look_again(is_stopped, settle) => {}
                }
            });
        };
        let this = self.clone();
        async move { this.blocking(looks).await }
    }

    /// Goes on with a task once it `is_known` what still runs of it. `interruption` is that of its
    /// controls.
    async fn settle_once(self, is_known: oneshot::Receiver<OpenTask>, interruption: Interruption) {
        let open = tokio::select! {
            biased;
            () = self.0.supervisor.stopping() => return,
            open = is_known => open,
        };
        let Ok(open) = open else {
            return;
        };
        let (project, id) = (open.project.clone(), open.task.id);
        let git_dir = open.git_dir.clone();
        match self.settle_open(open, &interruption).await {
            // Its checks run, with controls of their own.
            Ok(true) => return,
            Ok(false) => {}
            Err(error) => {
                let stop = interruption.requested();
                let ended = self.end_with_error((&project, id), &error, FAILURE, stop);
                if let Err(error) = ended.await {
                    let error = describe(&error);
                    tracing::error!(%project, task = %id, error, "{FAILURE}");
                }
            }
        }
        // As after every run: whatever is committed once a client knows of the end is of a person.
        self.note_where_it_left(&project, &git_dir, id).await;
        if let Some(running) = self.running().as_mut() {
            running.controls.remove(&(project.clone(), id));
        }
        self.0.to_start.notify_one();
        self.blocking(move |this| this.after_closing(&project, false))
            .await;
    }

    /// Records what becomes of the task that is `open`, and lets its checks run again if they are to.
    /// Returns whether they run.
    async fn settle_open(&self, open: OpenTask, stop: &Interruption) -> Result<bool, Error> {
        let (project, id) = (open.project.clone(), open.task.id);
        let open = Arc::new(open);
        for number in 0..open.groups() {
            let open = Arc::clone(&open);
            let record =
                move |this: &Self| open.record_left(number, &mut this.open_store(&open.project)?);
            self.until_store_works(id, FAILURE, record).await?;
        }
        loop {
            let open = Arc::clone(&open);
            let settle = move |this: &Self| {
                let mut store = this.open_store(&open.project)?;
                open.settle(&this.0.nook, &mut store, &this.0.environment)
            };
            let task = self.until_store_works(id, FAILURE, settle).await?;
            if task.state != TaskState::Verifying {
                return Ok(false);
            }
            if self.run_checks(&project, task, stop).await? {
                return Ok(true);
            }
            // Somebody has stopped it right then, which the store knows now.
        }
    }

    /// Runs the checks of `task` again, unless somebody has stopped it. Returns whether they run.
    async fn run_checks(
        &self,
        project: &ProjectName,
        task: Task,
        stop: &Interruption,
    ) -> Result<bool, Error> {
        let (project, stop) = (project.clone(), stop.clone());
        self.blocking(move |this| {
            let loaded = load_project(&this.0.nook, &project)?;
            // Whoever stops a task holds this, so no stop comes between the question and the start.
            let mut running = this.running();
            let running = running.as_mut().ok_or_else(Error::daemon_stopping)?;
            let may_run = !stop.is_requested();
            if may_run {
                running.start(this, &project, task, &loaded);
            }
            Ok(may_run)
        })
        .await
    }
}

#[cfg(test)]
mod tests;
