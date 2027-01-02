//! Keeping an agent or a lead from changing the gates of a later task here.
//!
//! nook keeps [what counted](crate::records::gates) when somebody began to work. If something else
//! counts before the next run, and GitHub does not have it, the project stops until a person has
//! looked at it. What GitHub has is not from an agent, which cannot push there. What could not be
//! read counts as something else than everything that comes later.

use std::sync::{Mutex, PoisonError};

use nook_protocol::stop::GatesChange;

use super::{Interruption, Scheduler};
use crate::Error;
use crate::records::config::{Counts, LoadedConfig};
use crate::records::gates::{Before, Counted, Heard, remember};
use crate::records::stop::{self, StoppedBy};
use crate::records::task::{Task, TaskState};
use crate::repository::project::{Project, ProjectName, Registry};
use crate::run::start::base::Asked;
use crate::system::error::describe;

/// The settings that count, as they were read at once.
struct Looked {
    registered: Project,
    /// An error if they are not valid, which does not keep nook from comparing them.
    loaded: Result<LoadedConfig, Error>,
    counts: Counted,
    change: Option<GatesChange>,
}

/// Of several that find the same change, one stops the project. A person agrees to what the stop
/// has named, so that must not change while they start the project.
static TURN: Mutex<()> = Mutex::new(());

impl Scheduler {
    /// The settings of the run that starts now, as GitHub has them by now. If someone at work has
    /// changed them here, this waits until a person has started the project again.
    pub(super) async fn settings_of_run(
        &self,
        project: &ProjectName,
        task: &Task,
        interruption: &Interruption,
    ) -> Result<((Project, LoadedConfig), Asked), Error> {
        loop {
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
            let (looked, heard) = self.look_at_gates(project, asked).await?;
            if looked.change.is_none() {
                let settings = self.blocking(move |this| {
                    let Looked {
                        registered,
                        loaded,
                        counts,
                        ..
                    } = looked;
                    let loaded = loaded?;
                    let (nook, name) = (&this.0.nook, &registered.name);
                    remember(nook, name, Some(counts), Before::Forgotten)?;
                    Ok::<_, Error>((registered, loaded))
                });
                return Ok((settings.await?, asked));
            }
            self.stop_for(project, heard).await?;
            let mut store = self.open_store(project)?;
            let cancel = std::pin::pin!(interruption.requested());
            stop::wait_until_started(&self.0.supervisor, &mut store, "the start", cancel).await?;
        }
    }

    async fn knows_base(&self, project: &ProjectName) -> bool {
        let status = self.base_status(project).await;
        status.is_some_and(|status| status.on_github.is_some())
    }

    /// If something has changed and GitHub was not asked before, it is asked now: a person can have
    /// pulled the change. That is so with `take_in_base = false` too.
    async fn look_at_gates(
        &self,
        project: &ProjectName,
        asked: Asked,
    ) -> Result<(Looked, Heard), Error> {
        let look = async |heard| {
            let name = project.clone();
            self.blocking(move |this| this.look_now(&name, heard)).await
        };
        if let Some(heard) = heard(asked) {
            return Ok((look(heard).await?, heard));
        }
        let looked = look(Heard::NoAnswer).await?;
        if looked.change.is_none() {
            return Ok((looked, Heard::NoAnswer));
        }
        let heard = heard(self.ask_github(project).await).unwrap_or(Heard::NoAnswer);
        Ok((look(heard).await?, heard))
    }

    fn look_now(&self, project: &ProjectName, heard: Heard) -> Result<Looked, Error> {
        let nook = &self.0.nook;
        let registered = Registry::load(nook)?.find_by_name(project)?;
        let which = Counts::read(nook, &registered)?;
        let counts = Counted::read(&registered, &which, &self.0.environment)?;
        let change = counts.change(nook, &registered, heard)?;
        let loaded = which.load(&registered.git_dir);
        Ok(Looked {
            registered,
            loaded,
            counts,
            change,
        })
    }

    /// Several runs can find the change at the same time. Whoever comes after the person has agreed
    /// to it must not stop the project again, so it looks once more when it is its turn.
    pub(super) async fn stop_for(&self, project: &ProjectName, heard: Heard) -> Result<(), Error> {
        let name = project.clone();
        self.blocking(move |this| {
            let _turn = TURN.lock().unwrap_or_else(PoisonError::into_inner);
            let (nook, project) = (&this.0.nook, &name);
            let looked = this.look_now(project, heard)?;
            let Some(change) = looked.change else {
                return Ok(());
            };
            let reason = change.to_string();
            // A lead can have changed it before the first task.
            let mut store = this.0.stores.create(project)?;
            let before = store.stop()?;
            let stop = store.stop_project(StoppedBy::Nook, Some(reason))?;
            // It can be stopped for something else already, also for an earlier change. Then it
            // stops once more for this.
            if before.as_ref() != Some(&stop) {
                tracing::warn!(%project, %stop, "stopped the project");
                looked.counts.name_in_stop(nook, &looked.registered)?;
            }
            Ok(())
        })
        .await
    }

    /// For a person who starts the project again. This must not keep them from it.
    pub(super) fn agree_to_gates(
        &self,
        project: &ProjectName,
        start: impl FnOnce() -> Result<(), Error>,
    ) -> Result<(), Error> {
        let _turn = TURN.lock().unwrap_or_else(PoisonError::into_inner);
        let agreed = self
            .look_now(project, Heard::NoAnswer)
            .and_then(|looked| looked.counts.agree(&self.0.nook, &looked.registered));
        if let Err(error) = agreed {
            log(project, &error);
        }
        start()
    }

    /// A lead starts to work in the `projects`.
    pub(super) async fn watch_gates(&self, projects: Vec<ProjectName>) {
        for project in projects {
            let name = project.clone();
            let watched = self.blocking(move |this| {
                let looked = this.look_now(&name, Heard::NoAnswer);
                let counts = { looked.map(|it| it.counts) }.inspect_err(|error| log(&name, error));
                // Somebody else can be at work, and have changed it.
                remember(&this.0.nook, &name, counts.ok(), Before::CountsIfWatched)
            });
            if let Err(error) = watched.await {
                log(&project, &error);
            }
        }
    }

    /// A task or a lead has just ended.
    pub(super) async fn look_at_gates_after(&self, project: &ProjectName) {
        let looked = async {
            let (looked, heard) = self.look_at_gates(project, Asked::No).await?;
            if looked.change.is_some() {
                self.stop_for(project, heard).await?;
            }
            let name = project.clone();
            self.blocking(move |this| {
                let is_at_work = || this.is_somebody_at_work(&name);
                let is_open = looked.change.is_some();
                let (nook, registered) = (&this.0.nook, &looked.registered);
                looked
                    .counts
                    .watch_on(nook, registered, is_open, is_at_work)
            })
            .await
        };
        if let Err(error) = looked.await {
            log(project, &error);
        }
    }

    fn is_somebody_at_work(&self, project: &ProjectName) -> bool {
        let runs_a_task = self.running().as_ref().is_some_and(|running| {
            let mut runs = running.controls.keys();
            runs.any(|(name, _)| name == project)
        });
        runs_a_task || self.0.leads.work_in(project)
    }
}

/// `None` if nobody was asked.
fn heard(asked: Asked) -> Option<Heard> {
    match asked {
        Asked::Answered => Some(Heard::Answer),
        Asked::NoAnswer => Some(Heard::NoAnswer),
        Asked::NotOnGitHub => Some(Heard::NotOnGitHub),
        Asked::No => None,
    }
}

fn log(project: &ProjectName, error: &Error) {
    let error = describe(error);
    tracing::error!(%project, error, "could not find out whether the nook.toml has changed");
}

#[cfg(test)]
mod tests;
