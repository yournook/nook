//! See [`crate::records::stop`].

use super::Scheduler;
use crate::Error;
use crate::records::stop::{Stop, StoppedBy};
use crate::records::store::EventStore;
use crate::records::store::kept::StopOf;
use crate::repository::project::{ProjectName, Registry};
use crate::run::interruption::Interruption;

impl Scheduler {
    /// What runs goes on to its end, unless `now` is set: then every task that runs is interrupted
    /// as [`stop`](Self::stop) does, and this waits until all of them have ended. Returns the stop
    /// that the project has then, which is the earlier one if that was by Nook, or by the user for
    /// the same reason.
    pub async fn stop_project(
        &self,
        project: ProjectName,
        reason: Option<String>,
        now: bool,
    ) -> Result<Stop, Error> {
        self.blocking(move |this| {
            Registry::load(&this.0.nook)?.find_by_name(&project)?;
            // A project can be stopped before its first task.
            let mut store = this.0.stores.create(&project)?;
            let stop = store.stop_project(StoppedBy::User, reason.as_deref().and_then(one_line))?;
            if now {
                this.interrupt_all_of(&project, &mut store)?;
            }
            Ok(stop)
        })
        .await
    }

    /// A lead cannot start one that Nook stopped, because the lead itself can be the reason.
    pub async fn start_project(&self, project: ProjectName) -> Result<(), Error> {
        self.blocking(move |this| {
            Registry::load(&this.0.nook)?.find_by_name(&project)?;
            let mut store = this.open_store(&project)?;
            let stop = store.stop()?.filter(|stop| stop.by == StoppedBy::Nook);
            if let Some(stop) = stop.filter(|_| this.is_for_a_lead()) {
                return Err(Error::other(format!(
                    "a person has to start the project, because {stop}; they can run `nook \
                     project start` in another terminal"
                )));
            }
            this.agree_to_gates(&project, || store.start_project())?;
            // A task may wait for an update before it is pushed.
            this.0.to_push.notify_one();
            this.0.to_start.notify_one();
            this.start_queued_of_now(&project);
            Ok(())
        })
        .await
    }

    /// Waits until all tasks are over. `store` is that of the project.
    fn interrupt_all_of(&self, project: &ProjectName, store: &mut EventStore) -> Result<(), Error> {
        let interrupted: Vec<_> = {
            // A task that started before the stop has its controls once this is locked.
            let running = self.running();
            let running = running.as_ref().ok_or_else(Error::daemon_stopping)?;
            let of_project = running
                .controls
                .iter()
                .filter(|((name, _), _)| name == project);
            let (ids, runs): (Vec<_>, Vec<_>) = of_project
                .map(|((_, id), controls)| (*id, &controls.interruption))
                .unzip();
            // Before the first one is told.
            Interruption::stop_with_project(&runs, || {
                store.keep_stop(StopOf::User, |id| ids.contains(&id));
            });
            ids
        };
        // A task whose start is a conflict waits again.
        interrupted
            .into_iter()
            .try_for_each(|id| self.wait_until_over(project, id))
    }
}

fn one_line(text: &str) -> Option<String> {
    let words: Vec<_> = text.split_whitespace().collect();
    (!words.is_empty()).then(|| words.join(" "))
}
