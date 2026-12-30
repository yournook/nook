//! Trying the gates of a project, see [`crate::run::trial`].

use std::path::PathBuf;

use super::Scheduler;
use crate::Error;
use crate::repository::project::ProjectName;
use crate::run::trial::{self, Plan, Teller, Trial, Watched};
use crate::system::room::Work;

/// Keeps other trials of a project from starting, and the project from being removed, until
/// it is dropped.
struct Trying {
    scheduler: Scheduler,
    project: ProjectName,
    /// Counts the trial as one that works, see [`crate::system::room`].
    _work: Work,
}

impl Trying {
    fn new(scheduler: &Scheduler, project: &ProjectName) -> Result<Self, Error> {
        let mut running = scheduler.running();
        let running = running.as_mut().ok_or_else(Error::daemon_stopping)?;
        if !running.trying.insert(project.clone()) {
            return Err(Error::other(
                "the gates of this project are being tried already; try again when that is over",
            ));
        }
        Ok(Self {
            scheduler: scheduler.clone(),
            project: project.clone(),
            _work: scheduler.0.supervisor.room().work(),
        })
    }
}

impl Drop for Trying {
    fn drop(&mut self) {
        if let Some(running) = self.scheduler.running().as_mut() {
            running.trying.remove(&self.project);
        }
    }
}

impl Scheduler {
    /// Runs the setup and the gates once for the project whose working tree contains `dir`,
    /// and returns what tells how that goes. The trial stops when it is dropped.
    ///
    /// It takes no slot of the tasks, but counts as active, so that the daemon does not stop
    /// for a newer client meanwhile, and removes the worktree before it stops.
    ///
    /// # Errors
    ///
    /// Fails once the scheduler is closed, if `dir` is in no registered repository, if a
    /// `nook.toml` is not valid, if there is nothing to run or no commit, if the project is
    /// stopped, and while another trial of the project runs.
    pub async fn try_gates(&self, dir: PathBuf) -> Result<Watched, Error> {
        let plan = self
            .blocking(move |this| {
                let plan = Plan::read(&this.0.nook, &dir)?;
                match this.open_store(&plan.project.name)?.stop()? {
                    Some(stop) => Err(Error::ProjectStopped { stop }),
                    None => Ok(plan),
                }
            })
            .await?;
        let trying = Trying::new(self, &plan.project.name)?;
        let (teller, watched) = trial::channel();
        let run = self.clone().run_trial(plan, trying, teller);
        let mut running = self.running();
        let running = running.as_mut().ok_or_else(Error::daemon_stopping)?;
        running.tasks.spawn(run);
        Ok(watched)
    }

    async fn run_trial(self, plan: Plan, trying: Trying, teller: Teller) {
        let trial = Trial {
            nook: &self.0.nook,
            supervisor: &self.0.supervisor,
            line: &self.0.line,
            environment: self.0.environment.with_overrides(&plan.config.env),
            plan: &plan,
        };
        let Teller { messages, stopped } = teller;
        let last = trial.run(&messages, stopped).await;
        // A client that hears that it is over can start another one.
        drop(trying);
        let _ = messages.send(last);
    }
}
