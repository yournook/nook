//! What is left of a lead by a daemon that could not end it in order, by a project that is removed,
//! and by a group that has other projects now or is dissolved.

use std::path::PathBuf;
use std::time::SystemTime;

use tokio::runtime::Handle;
use tokio::sync::oneshot;

use super::hear::ended_because;
use super::{Scheduler, settled};
use crate::Error;
use crate::error::describe;
use crate::lead::copy::next_conversation;
use crate::lead::key::LeadKey;
use crate::lead::program::Program;
use crate::lead::record::Record;
use crate::lead::seat::Alone;
use crate::project::{ProjectName, Registry};
use crate::recovery;
use crate::task_git::remove_dir;
use crate::worktree::is_gone;

impl Scheduler {
    /// Looks after the leads that an earlier daemon has left unfinished, and after those of removed
    /// projects and of groups that are not as their leads know them. Returns once it has a hold on each
    /// of them, so that a talk waits until that is done. It must be called before a client is served.
    pub(crate) async fn look_after_leads(&self) {
        for lead in self.blocking(Self::unfinished_leads).await {
            let alone = self.0.leads.seat(&lead).alone().await;
            // If this daemon is about to end, the next one does it.
            let _ = self.0.leads.run(self.clone().finish_lead(lead, alone));
        }
    }

    /// Looks after the leads of the groups that have other projects now, or are gone. A program that
    /// goes on in a conversation that knows more than its group has ends, also if it works. This waits
    /// for none of that, and the next talk and the next daemon find what is not done.
    pub(in crate::scheduler) fn look_after_groups(&self) {
        let kept = Record::read_all(&self.0.nook).into_iter();
        let mut leads = self.0.leads.known();
        // One that starts right now can have found out before what its group has, and has no record yet.
        leads.extend(kept.map(|(lead, _)| lead));
        for lead in leads.into_iter().filter(LeadKey::is_group) {
            // If this daemon is about to end, the next one does it.
            let _ = self.0.leads.run(self.clone().look_after_group(lead));
        }
    }

    /// Lets the lead of each group know which projects the group had `before` and does not have now.
    /// One can be back before [`look_after_groups`](Self::look_after_groups) gets to that lead. Only
    /// this daemon knows of that: after the next one has started, the conversation goes on, and it reads
    /// nothing that is not in the group. The caller holds what keeps the groups as they are.
    pub(in crate::scheduler) fn note_gone(&self, before: &Registry) {
        // Without the registry, that look still finds each one that stays away.
        let Ok(now) = Registry::load(&self.0.nook) else {
            return;
        };
        for group in before.groups() {
            let lead = LeadKey::Group(group.id);
            // A group that is dissolved never comes back with this ID.
            if let Ok(owner) = lead.owner(&now) {
                let gone = group.projects.into_iter().filter(|it| !owner.has(it));
                self.0.leads.seat(&lead).lost(gone);
            }
        }
    }

    async fn look_after_group(self, lead: LeadKey) {
        let seat = self.0.leads.seat(&lead);
        loop {
            let (alone, program) = settled(&seat).await;
            let of = lead.clone();
            let looks = self.blocking(move |this| {
                let record = Record::read(&this.0.nook.lead_record(&of))?;
                let registry = Registry::load(&this.0.nook)?;
                let is_unfinished = this.has_left_something(&registry, &of, &record);
                Ok::<_, Error>((this.why_over(&of, &record)?, is_unfinished))
            });
            match (looks.await, program) {
                (Err(error), _) => return not_looked_after(&lead, &error),
                (Ok((Some(why), _)), Some(program)) => {
                    program.stop(&ended_because(&why));
                    drop(alone);
                    // Whoever runs it needs the lead for itself, and looks at the copies.
                    program.until_over().await;
                }
                (Ok((_, true)), None) => return self.finish_lead(lead, alone).await,
                (Ok(_), _) => return,
            }
        }
    }

    /// Looks after `lead`, of which no program runs that this daemon has started.
    async fn finish_lead(self, lead: LeadKey, alone: Alone) {
        // While the program can still run, all of it stays as it is.
        let stopped = self.stop_left(&lead).await;
        self.blocking(move |this| {
            let _alone = alone;
            if let Err(error) = stopped.and_then(|()| this.look_after_lead(&lead)) {
                // The next talk finds the same and says so.
                not_looked_after(&lead, &error);
            }
            // Its conversation can be over, also if the rest failed.
            this.0.leads.tell();
        })
        .await;
    }

    fn unfinished_leads(&self) -> Vec<LeadKey> {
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
        let left = left.filter(|(lead, record)| self.has_left_something(&registry, lead, record));
        left.map(|(lead, _)| lead).collect()
    }

    /// Whether there is something to do for `lead` while no program of it runs: an earlier one was not
    /// ended in order, or it has more than its project or group in the `registry` has.
    fn has_left_something(&self, registry: &Registry, lead: &LeadKey, record: &Record) -> bool {
        record.is_unfinished()
            || match lead.owner(registry) {
                Ok(owner) => self.has_more_than(lead, record, &owner),
                Err(_) => self.is_to_clear(lead, record),
            }
    }

    /// Whether `lead` with this `record` has left something that goes with its project or group.
    fn is_to_clear(&self, lead: &LeadKey, record: &Record) -> bool {
        let dirs = [self.0.nook.lead_copies(lead), self.0.nook.lead_gits(lead)];
        // What cannot be looked at can be there.
        let is_there = |dir: &PathBuf| !matches!(is_gone(dir), Ok(true));
        !record.is_empty() || dirs.iter().any(is_there)
    }

    /// Stops what an earlier program of `lead` has left as far as Nook knows, if there is something.
    /// The caller holds the [`Seat::alone`](crate::lead::seat::Seat::alone), and no program runs that
    /// this daemon has started for it and not given up.
    ///
    /// # Errors
    ///
    /// Fails if it can still run, because it would go on in a copy that is another one or gone.
    pub(super) async fn stop_left(&self, lead: &LeadKey) -> Result<(), Error> {
        let lead = lead.clone();
        let stops = self.blocking(move |this| {
            let nook = &this.0.nook;
            let record = Record::read(&nook.lead_record(&lead))?;
            let ran = record.talk.and_then(|talk| talk.process);
            Ok::<_, Error>(ran.and_then(|ran| {
                Handle::current().block_on(recovery::lead::stop_left(nook, &lead, &ran))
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

    /// Goes on where the daemon was that ran `lead`, whose program is over.
    fn look_after_lead(&self, lead: &LeadKey) -> Result<(), Error> {
        let file = self.0.nook.lead_record(lead);
        let mut record = Record::read(&file)?;
        let owner = lead.owner(&Registry::load(&self.0.nook)?);
        let Some(owner) = owner.ok().filter(|_| !record.is_removed) else {
            return self.finish_removal(lead);
        };
        self.take_back(lead, &mut record)?;
        let conversation = record.conversation();
        self.look_once_more(lead, &mut record, conversation);
        if let Some(talk) = &mut record.talk {
            talk.process = None;
        }
        record.write(&file)?;
        self.let_go(lead, &mut record, &owner)
    }

    /// Takes a start of `lead` back that failed, so that everybody finds the conversation before it, and
    /// removes what was made for the new one. Something of the lead that is kept there stays.
    pub(super) fn take_back(&self, lead: &LeadKey, record: &mut Record) -> Result<(), Error> {
        let Some(number) = record.take_back() else {
            return Ok(());
        };
        let nook = &self.0.nook;
        record.write(&nook.lead_record(lead))?;
        if is_gone(&nook.lead_changes(lead, number)) == Ok(true)
            && let Err(error) = remove_dir(&nook.lead_conversation(lead, number))
        {
            // It is only listed then as a conversation in which nothing ran.
            let error = describe(&error);
            tracing::error!(%lead, error, "could not delete what a failed start has left");
        }
        Ok(())
    }

    /// The same for a start that has just failed. If this does not work, the next start or the next daemon
    /// does it.
    pub(super) fn take_back_start(&self, lead: &LeadKey) {
        let record = Record::read(&self.0.nook.lead_record(lead));
        if let Err(error) = record.and_then(|mut record| self.take_back(lead, &mut record)) {
            not_looked_after(lead, &error);
        }
    }

    /// Deletes the copies of a lead whose project is removed or whose group is dissolved, and gives up
    /// its conversation, also for a later project of the same name. What Nook keeps of its
    /// conversations stays. No program of it may run.
    pub(super) fn finish_removal(&self, lead: &LeadKey) -> Result<(), Error> {
        let file = self.0.nook.lead_record(lead);
        let mut record = Record::read(&file)?;
        self.remove_all_copies(lead, &mut record)?;
        record.end_talk(SystemTime::now());
        // A record that somebody moved away knew of more than this one.
        record.first = next_conversation(&self.0.nook, lead)?.max(record.last + 1);
        record.last = record.first - 1;
        record.said.clear();
        record.forget_did();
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
            let _ = tell.send(this.try_remove_with_lead(project.into(), remove).await);
        };
        self.0.leads.run(removes)?;
        told.await.unwrap_or_else(|_| Err(Error::daemon_stopping()))
    }

    async fn try_remove_with_lead<T: Send + 'static>(
        &self,
        lead: LeadKey,
        remove: impl FnOnce(&Self, Option<&Program>) -> Result<T, Error> + Send + 'static,
    ) -> Result<T, Error> {
        self.find_registered(&lead).await?;
        let seat = self.0.leads.seat(&lead);
        let (alone, program) = settled(&seat).await;
        let not_removed = |error: Error| {
            let error = describe(&error);
            Error::other(format!("the project was not removed: {error}"))
        };
        if program.is_none() {
            self.stop_left(&lead).await.map_err(not_removed)?;
        }
        let (of, runs) = (lead.clone(), program.clone());
        let removed = self.blocking(move |this| {
            let _alone = alone;
            let file = this.0.nook.lead_record(&of);
            // Before the project goes, because nobody could end a conversation that cannot be read.
            let mut record = Record::read(&file).map_err(not_removed)?;
            let removed = remove(this, runs.as_deref())?;
            // From here on, no later project of the same name gets the conversation.
            let noted = if this.is_to_clear(&of, &record) {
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
            Ok(true) => self.clear_up(&lead, seat.alone().await).await,
            Ok(false) => Ok(()),
            Err(error) => Err(error),
        };
        cleared.map_err(|error: Error| {
            Error::other(format!(
                "the project was removed, but not all that its lead has left in {}: {}; Nook tries \
                 that again when its daemon starts next",
                self.0.nook.lead(&lead).display(),
                describe(&error)
            ))
        })?;
        Ok(removed)
    }

    /// Finishes the removal of the project of `lead` once its program is over.
    async fn clear_up(&self, lead: &LeadKey, alone: Alone) -> Result<(), Error> {
        let file = self.0.nook.lead_record(lead);
        let record = self.blocking(move |_| Record::read(&file)).await?;
        // Somebody can have added a project of the same name and talked with its lead.
        if !record.is_removed {
            return Ok(());
        }
        // Its end can have failed.
        self.stop_left(lead).await?;
        let lead = lead.clone();
        self.blocking(move |this| {
            let _alone = alone;
            this.finish_removal(&lead)
        })
        .await
    }
}

fn not_looked_after(lead: &LeadKey, error: &Error) {
    let error = describe(error);
    tracing::error!(%lead, error, "could not look after a lead");
}

#[cfg(test)]
mod tests;
