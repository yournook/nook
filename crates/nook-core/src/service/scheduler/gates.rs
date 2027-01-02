//! Keeping an agent or a lead from changing the gates of a later task with a commit in the default
//! branch here.
//!
//! Who made a commit is not known. So while an agent of a task or a lead is at work, nook
//! [remembers](Known) the `nook.toml` that counts. If another one counts before the next run, and
//! GitHub does not have it, the project stops until a person has looked at it. A commit that GitHub
//! has is not from an agent, which cannot push there.

use std::sync::{Mutex, PoisonError};

use nook_protocol::lead::LeadOf;
use nook_protocol::stop::gates_changed;

use super::{Interruption, Scheduler};
use crate::Error;
use crate::records::config::{Before, LoadedConfig, is_new_here, load_project, remember};
use crate::records::github_base;
use crate::records::stop::{self, StoppedBy};
use crate::records::task::{Task, TaskState};
use crate::repository::project::{Project, ProjectName, Registry};
use crate::run::start::base::Asked;
use crate::system::error::describe;

impl Scheduler {
    /// The settings of the run that starts now, as GitHub has them by now. If someone at work has
    /// changed them here, this waits until a person has started the project again.
    pub(super) async fn settings_of_run(
        &self,
        project: &ProjectName,
        task: &Task,
        interruption: &Interruption,
    ) -> Result<((Project, LoadedConfig), Asked), Error> {
        let asked = if task.state == TaskState::Verifying && self.knows_base(project).await {
            Asked::No
        } else {
            tokio::select! {
                asked = self.ask_before_a_run(project) => asked,
                // The next step ends the run.
                () = interruption.requested() => Asked::NoAnswer,
                () = self.0.supervisor.stopping() => Asked::NoAnswer,
            }
        };
        let mut was_asked = asked != Asked::No;
        loop {
            // What is returned is what was looked at, because the branch can move at any time.
            let (registered, loaded, is_changed) = self.settings_now(project).await?;
            if !is_changed {
                let remembered = self.blocking(move |this| {
                    remember(&this.0.nook, &registered, &loaded, Before::Forgotten)?;
                    Ok::<_, Error>((registered, loaded))
                });
                return Ok((remembered.await?, asked));
            }
            // A person can have pulled the change.
            if !was_asked {
                self.ask_before_a_run(project).await;
                was_asked = true;
                continue;
            }
            self.stop_for(project).await?;
            let mut store = self.open_store(project)?;
            let cancel = std::pin::pin!(interruption.requested());
            stop::wait_until_started(&self.0.supervisor, &mut store, "the start", cancel).await?;
        }
    }

    async fn knows_base(&self, project: &ProjectName) -> bool {
        let status = self.base_status(project).await;
        status.is_some_and(|status| status.on_github.is_some())
    }

    /// The settings that count, and whether someone at work can have changed them.
    async fn settings_now(
        &self,
        project: &ProjectName,
    ) -> Result<(Project, LoadedConfig, bool), Error> {
        let name = project.clone();
        self.blocking(move |this| {
            let (registered, loaded) = load_project(&this.0.nook, &name)?;
            let is_changed = is_new_here(&this.0.nook, &registered, &loaded)?;
            Ok((registered, loaded, is_changed))
        })
        .await
    }

    /// Several runs can find the change at the same time. Whoever comes after the person has agreed
    /// to it must not stop the project again, so it looks once more when it is its turn.
    async fn stop_for(&self, project: &ProjectName) -> Result<(), Error> {
        static TURN: Mutex<()> = Mutex::new(());
        let name = project.clone();
        self.blocking(move |this| {
            let _turn = TURN.lock().unwrap_or_else(PoisonError::into_inner);
            let (nook, project) = (&this.0.nook, &name);
            let (registered, loaded) = load_project(nook, project)?;
            if !is_new_here(nook, &registered, &loaded)? {
                return Ok(());
            }
            let reason = gates_changed(&loaded.branch);
            tracing::warn!(%project, reason, "stopped the project");
            // A lead can have changed it before the first task.
            let mut store = this.0.stores.create(project)?;
            let stop = store.stop_project(StoppedBy::Nook, Some(reason.clone()))?;
            // Whoever starts the project again agrees to what its reason says. It can be stopped
            // for something else already, and then it stops once more for this.
            if stop.reason == Some(reason) {
                remember(nook, &registered, &loaded, Before::Forgotten)?;
            }
            Ok(())
        })
        .await
    }

    /// A lead starts to work in the `projects`.
    pub(super) async fn watch_gates(&self, projects: Vec<ProjectName>) {
        for project in projects {
            let name = project.clone();
            let watched = self.blocking(move |this| {
                let (registered, loaded) = load_project(&this.0.nook, &name)?;
                // Somebody else can be at work, and have changed it.
                remember(&this.0.nook, &registered, &loaded, Before::CountsIfWatched)
            });
            if let Err(error) = watched.await {
                log(&project, &error);
            }
        }
    }

    /// A task or a lead has just ended.
    pub(super) async fn look_at_gates_after(&self, project: &ProjectName) {
        let looked = async {
            let (_, _, is_changed) = self.settings_now(project).await?;
            if is_changed {
                self.ask_before_a_run(project).await;
                self.stop_for(project).await?;
            }
            let name = project.clone();
            self.blocking(move |this| {
                let nook = &this.0.nook;
                let stop = this.open_store(&name)?.stop()?;
                if stop.is_some_and(|stop| stop.by == StoppedBy::Nook) {
                    // With a changed setting, another repository can have said what GitHub has.
                    github_base::forget(nook, &name, None)?;
                }
                let groups = Registry::load(nook)?.groups().into_iter();
                let groups = groups.filter(|group| group.projects.contains(&name));
                let mut leads: Vec<_> = groups.map(|group| LeadOf::Group(group.id)).collect();
                leads.push(LeadOf::Project(name.clone()));
                github_base::change(nook, &name, |known| {
                    known.is_watched = this.is_somebody_at_work(&name, &leads);
                })
            })
            .await
        };
        if let Err(error) = looked.await {
            log(project, &error);
        }
    }

    fn is_somebody_at_work(&self, project: &ProjectName, leads: &[LeadOf]) -> bool {
        let runs_a_task = self.running().as_ref().is_some_and(|running| {
            let mut runs = running.controls.keys();
            runs.any(|(name, _)| name == project)
        });
        runs_a_task || { leads.iter() }.any(|of| self.0.leads.seat(of).program().is_some())
    }
}

fn log(project: &ProjectName, error: &Error) {
    let error = describe(error);
    tracing::error!(%project, error, "could not find out whether the nook.toml has changed");
}

#[cfg(test)]
mod tests;
