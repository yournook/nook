//! What is left of a lead by a daemon that could not end it in order, and by a project that is
//! removed.

use std::path::PathBuf;

use tokio::runtime::Handle;
use tokio::sync::oneshot;

use super::{Scheduler, settled};
use crate::Error;
use crate::error::describe;
use crate::lead::program::Program;
use crate::lead::record::Record;
use crate::lead::seat::Alone;
use crate::project::{ProjectName, Registry};
use crate::recovery;
use crate::worktree::is_gone;

impl Scheduler {
    /// Looks after the leads that an earlier daemon has left unfinished, and after those of removed
    /// projects. Returns once it has a hold on each of them, so that a talk waits until that is done.
    /// It must be called before a client is served.
    pub(crate) async fn look_after_leads(&self) {
        for name in self.blocking(Self::unfinished_leads).await {
            let alone = self.0.leads.seat(&name).alone().await;
            let this = self.clone();
            let looks = async move {
                // While the program can still run, all of it stays as it is.
                let stopped = this.stop_left(&name).await;
                this.blocking(move |this| {
                    let _alone = alone;
                    if let Err(error) = stopped.and_then(|()| this.look_after_lead(&name)) {
                        // The next talk finds the same and says so.
                        let error = describe(&error);
                        tracing::error!(project = %name, error, "could not look after a lead");
                    }
                })
                .await;
            };
            // If this daemon is about to end, the next one does it.
            let _ = self.0.leads.run(looks);
        }
    }

    fn unfinished_leads(&self) -> Vec<ProjectName> {
        let registry = match Registry::load(&self.0.nook) {
            Ok(registry) => registry,
            Err(error) => {
                // Without it, every project looks like one that is removed.
                let error = describe(&error);
                tracing::error!(error, "could not find out which leads are left");
                return Vec::new();
            }
        };
        let left = Record::read_all(&self.0.nook).into_iter();
        let left = left.filter(|(name, record)| {
            let is_registered = registry.find_by_name(name).is_ok();
            record.is_unfinished() || (!is_registered && self.is_to_clear(name, record))
        });
        left.map(|(name, _)| name).collect()
    }

    /// Whether the lead of `name` with this `record` has left something that goes with its project.
    fn is_to_clear(&self, name: &ProjectName, record: &Record) -> bool {
        let dirs = [self.0.nook.lead_copy(name), self.0.nook.lead_git(name)];
        // What cannot be looked at can be there.
        let is_there = |dir: &PathBuf| !matches!(is_gone(dir), Ok(true));
        !record.is_empty() || dirs.iter().any(is_there)
    }

    /// Stops what an earlier program of the lead of `name` has left as far as Nook knows, if there is
    /// something. The caller holds the [`Seat::alone`](crate::lead::seat::Seat::alone), and no
    /// program runs that this daemon has started for it and not given up.
    ///
    /// # Errors
    ///
    /// Fails if it can still run, because it would go on in a copy that is another one or gone.
    pub(super) async fn stop_left(&self, name: &ProjectName) -> Result<(), Error> {
        let name = name.clone();
        let stops = self.blocking(move |this| {
            let nook = &this.0.nook;
            let record = Record::read(&nook.lead_record(&name))?;
            let ran = record.talk.and_then(|talk| talk.process);
            Ok::<_, Error>(ran.and_then(|ran| {
                Handle::current().block_on(recovery::lead::stop_left(nook, &name, &ran))
            }))
        });
        match stops.await? {
            None => Ok(()),
            Some(why) => Err(Error::other(format!(
                "its program of an earlier talk is not over, because {why}; Nook could not prove \
                 that this is the program, or could not stop it; end it yourself and try again"
            ))),
        }
    }

    /// Goes on where the daemon was that ran the lead of `name`, whose program is over.
    fn look_after_lead(&self, name: &ProjectName) -> Result<(), Error> {
        let file = self.0.nook.lead_record(name);
        let mut record = Record::read(&file)?;
        let registered = Registry::load(&self.0.nook)?.find_by_name(name);
        if record.is_removed || registered.is_err() {
            return self.finish_removal(name);
        }
        let conversation = record.conversation();
        self.look_once_more(name, &mut record, conversation);
        if let Some(talk) = &mut record.talk {
            talk.process = None;
        }
        record.write(&file)
    }

    /// Deletes the copy of a lead whose project is removed, and gives up its conversation, also for a
    /// later project of the same name. What Nook keeps of its conversations stays. No program of it
    /// may run.
    pub(super) fn finish_removal(&self, name: &ProjectName) -> Result<(), Error> {
        let file = self.0.nook.lead_record(name);
        let mut record = Record::read(&file)?;
        let conversation = record.conversation();
        self.private_copy(name).remove(&mut record, conversation)?;
        record.talk = None;
        record.said.clear();
        record.behind = None;
        record.is_silent = false;
        record.is_removed = false;
        record.write(&file)
    }

    /// Lets `remove` remove `project`, and then clears up what its lead has left. `remove` gets the
    /// program of the lead if it runs, and has to end it. This goes on to its end if the client is
    /// gone.
    ///
    /// # Errors
    ///
    /// Fails with the errors of `remove`, and before that if there is no such project or if nobody can
    /// tell what its lead has left. Also fails if the project is gone and not all of the lead is, and
    /// says so.
    pub(in crate::scheduler) async fn remove_with_lead<T: Send + 'static>(
        &self,
        project: ProjectName,
        remove: impl FnOnce(&Self, Option<&Program>) -> Result<T, Error> + Send + 'static,
    ) -> Result<T, Error> {
        let (tell, told) = oneshot::channel();
        let this = self.clone();
        let removes = async move {
            let _ = tell.send(this.try_remove_with_lead(project, remove).await);
        };
        self.0.leads.run(removes)?;
        told.await.unwrap_or_else(|_| Err(Error::daemon_stopping()))
    }

    async fn try_remove_with_lead<T: Send + 'static>(
        &self,
        project: ProjectName,
        remove: impl FnOnce(&Self, Option<&Program>) -> Result<T, Error> + Send + 'static,
    ) -> Result<T, Error> {
        self.find_registered(&project).await?;
        let seat = self.0.leads.seat(&project);
        let (alone, program) = settled(&seat).await;
        let not_removed = |error: Error| {
            let error = describe(&error);
            Error::other(format!("the project was not removed: {error}"))
        };
        if program.is_none() {
            self.stop_left(&project).await.map_err(not_removed)?;
        }
        let (name, runs) = (project.clone(), program.clone());
        let removed = self.blocking(move |this| {
            let _alone = alone;
            let file = this.0.nook.lead_record(&name);
            // Before the project goes, because nobody could end a conversation that cannot be read.
            let mut record = Record::read(&file).map_err(not_removed)?;
            let removed = remove(this, runs.as_deref())?;
            // From here on, no later project of the same name gets the conversation.
            let noted = if this.is_to_clear(&name, &record) {
                record.is_removed = true;
                record.write(&file).map(|()| true)
            } else {
                Ok(false)
            };
            Ok((removed, noted))
        });
        let (removed, noted) = removed.await?;
        if let Some(program) = program {
            // Whoever runs it needs the lead for itself, and looks at the copy.
            program.until_over().await;
        }
        let cleared = match noted {
            Ok(true) => self.clear_up(&project, seat.alone().await).await,
            Ok(false) => Ok(()),
            Err(error) => Err(error),
        };
        cleared.map_err(|error: Error| {
            Error::other(format!(
                "the project was removed, but not all that its lead has left in {}: {}; Nook tries \
                 that again when its daemon starts next",
                self.0.nook.lead(&project).display(),
                describe(&error)
            ))
        })?;
        Ok(removed)
    }

    /// Finishes the removal of the project of `name` once its program is over.
    async fn clear_up(&self, name: &ProjectName, alone: Alone) -> Result<(), Error> {
        let file = self.0.nook.lead_record(name);
        let record = self.blocking(move |_| Record::read(&file)).await?;
        // Somebody can have added a project of the same name and talked with its lead.
        if !record.is_removed {
            return Ok(());
        }
        // Its end can have failed.
        self.stop_left(name).await?;
        let name = name.clone();
        self.blocking(move |this| {
            let _alone = alone;
            this.finish_removal(&name)
        })
        .await
    }
}

#[cfg(test)]
mod tests;
