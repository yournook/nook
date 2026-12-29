//! The conversations with a lead: how they stand, clearing one, and reading it.

use std::fs;
use std::time::{Duration, SystemTime};

use tokio::sync::oneshot;
use tokio::time::{Instant, timeout_at};

use super::{Scheduler, settled};
use crate::Error;
use crate::error::describe;
use crate::event::from_millis;
use crate::lead::copy::{changes, conversations};
use crate::lead::decide::at_rest;
use crate::lead::key::{LeadKey, Owner};
use crate::lead::program::Program;
use crate::lead::protocol::{ClearedLead, LeadChange, LeadEnd, LeadStatus};
use crate::lead::record::Record;
use crate::project::Registry;
use crate::task_log;
use crate::task_text::Text;
use crate::worktree::is_gone;

/// Why the program ends then, which also has to be true if the conversation cannot be cleared after
/// that. Whoever clears it knows this, and the next one is new.
const CLEARED: &str =
    "Nook ended the program of the lead, because somebody wanted to clear its conversation.";

/// How long a list of the leads waits for those that Nook has something to do with, all together.
const PATIENCE: Duration = Duration::from_secs(2);

/// What a step to clear a conversation has come to.
enum Step {
    Cleared(ClearedLead),
    /// The program ends that goes on in the conversation with this number.
    Ends(u32),
}

impl Scheduler {
    /// The leads of all projects, sorted by the names of the projects, and then those of all groups. What
    /// is wrong with one is said there and hides no other, and one that Nook has something to do with for
    /// long holds up no other.
    ///
    /// # Errors
    ///
    /// Fails if nobody can tell which projects there are.
    pub async fn leads(&self) -> Result<Vec<LeadStatus>, Error> {
        let registry = self.blocking(|this| Registry::load(&this.0.nook)).await?;
        let until = Instant::now() + PATIENCE;
        let projects = registry.projects().map(|it| LeadKey::Project(it.name));
        let mut projects: Vec<_> = projects.collect();
        projects.sort_unstable();
        let groups = registry.groups().into_iter();
        let groups = groups.map(|it| LeadKey::Group(it.id));
        let mut leads = Vec::new();
        for lead in projects.into_iter().chain(groups) {
            let owner = lead.owner(&registry)?;
            let seat = self.0.leads.seat(&lead);
            let Ok((alone, program)) = timeout_at(until, settled(&seat)).await else {
                let busy = "Nook has something to do with this lead now; try it again in a moment";
                leads.push(unknown(&lead, owner, busy.to_owned()));
                continue;
            };
            let status = self.blocking(move |this| {
                let _alone = alone;
                this.status_of(&lead, owner, program.as_deref())
            });
            leads.push(status.await);
        }
        Ok(leads)
    }

    /// How the lead of `owner` stands, whose `program` runs if there is one.
    fn status_of(&self, key: &LeadKey, owner: Owner, program: Option<&Program>) -> LeadStatus {
        let read = || {
            let mut record = Record::read(&self.0.nook.lead_record(key))?;
            // A start that failed can still be there, such as after the disk was full.
            record.take_back();
            let talk = record.talk.as_ref().filter(|_| !record.is_removed);
            let lead = { talk.map(|_| self.lead_of(key, &record, program)) }.transpose()?;
            // Whoever clears a conversation has not decided about its plans.
            let plans = if lead.is_some() {
                Vec::new()
            } else {
                let mut plans = self.plans_that_wait(key, &record);
                // Nothing else says that Nook cannot begin one by itself.
                plans.extend(self.0.leads.wakes().troubles(key));
                plans
            };
            let mut cleared = conversations(&self.0.nook, key)?;
            cleared.retain(|number| talk.is_none_or(|talk| talk.number != *number));
            let state = match program {
                Some(program) => program.shown(),
                None => at_rest(talk.is_some_and(|talk| talk.is_answered)),
            };
            let ends = cleared.iter().filter_map(|&number| {
                let recorded = record.ended.get(&number).copied().map(from_millis);
                let ended_at = recorded.or_else(|| {
                    let logs = self.0.nook.lead_conversation(key, number);
                    let log = fs::metadata(task_log::agent_stdout(&logs));
                    log.and_then(|log| log.modified()).ok()
                })?;
                Some(LeadEnd {
                    conversation: number,
                    ended_at,
                })
            });
            let ends = ends.collect();
            Ok::<_, Error>((state, lead, plans, cleared, ends))
        };
        match read() {
            Ok((state, lead, plans, cleared, ends)) => LeadStatus {
                state: Some(state),
                lead,
                plans,
                cleared,
                ends,
                error: None,
                ..unknown(key, owner, String::new())
            },
            Err(error) => unknown(key, owner, describe(&error)),
        }
    }

    /// Ends the conversation with `lead` for good, so that the next talk begins a new one. Its program
    /// ends, also if it works. What was said and changed is kept. This goes on to its end if the client
    /// is gone.
    ///
    /// # Errors
    ///
    /// Fails if there is no such project, group, or conversation, and if what the lead has changed could
    /// not be kept. The conversation is not cleared then.
    pub async fn clear_lead(&self, lead: LeadKey) -> Result<ClearedLead, Error> {
        let (tell, told) = oneshot::channel();
        let this = self.clone();
        self.0.leads.run(async move {
            let _ = tell.send(this.try_clear_lead(lead).await);
        })?;
        told.await.unwrap_or_else(|_| Err(Error::daemon_stopping()))
    }

    async fn try_clear_lead(&self, lead: LeadKey) -> Result<ClearedLead, Error> {
        self.find_registered(&lead).await?;
        let seat = self.0.leads.seat(&lead);
        let mut wanted = None;
        loop {
            let (alone, program) = settled(&seat).await;
            if program.is_none() {
                self.stop_left(&lead).await.map_err(not_cleared)?;
            }
            let (of, runs) = (lead.clone(), program.clone());
            let step = self.blocking(move |this| {
                let _alone = alone;
                this.clear_step(&of, runs.as_deref(), wanted)
            });
            match step.await? {
                Step::Cleared(cleared) => return Ok(cleared),
                Step::Ends(number) => wanted = Some(number),
            }
            if let Some(program) = program {
                // Whoever runs it needs the lead for itself, and looks at the copy.
                program.until_over().await;
            }
        }
    }

    /// Clears the conversation of `lead`, or ends its `program` if that runs. Only the conversation
    /// `wanted` is cleared, if it is known by now.
    fn clear_step(
        &self,
        lead: &LeadKey,
        program: Option<&Program>,
        wanted: Option<u32>,
    ) -> Result<Step, Error> {
        let file = self.0.nook.lead_record(lead);
        let mut record = Record::read(&file)?;
        self.take_back(lead, &mut record).map_err(not_cleared)?;
        let talk = record.talk.as_ref().filter(|_| !record.is_removed);
        let talk = talk.ok_or_else(|| no_talk(lead, &record))?;
        let (number, knows) = (talk.number, talk.projects.clone());
        if wanted.is_some_and(|wanted| wanted != number) {
            return Err(Error::other(
                "somebody else has just cleared this conversation, and a new one has begun",
            ));
        }
        if let Some(program) = program {
            program.stop(CLEARED);
            return Ok(Step::Ends(number));
        }
        { self.take_out_all(lead, &mut record, number) }.map_err(not_cleared)?;
        let changes = changes(&self.0.nook, lead, number)?.into_iter();
        let mut said = std::mem::take(&mut record.said);
        // Also if its last answer was not complete.
        said.retain(|it| !it.starts_with(CLEARED));
        let now = SystemTime::now();
        let mut did = self.all_done_by(lead, &record, (number, &knows), &mut said);
        did.retain(|it| it.is_new);
        record.see_did(now);
        record.end_talk(now);
        record.write(&file)?;
        // Whoever begins anew wants Nook to try it again.
        self.0.leads.wakes().forget_starts(lead);
        self.0.leads.tell();
        let tasks = self.tasks_of_lead(lead, number, &knows, &mut said);
        said.extend(self.plans_that_wait(lead, &record));
        Ok(Step::Cleared(ClearedLead {
            conversation: number,
            tasks,
            said,
            changes: changes.map(|it| LeadChange::new(it, &knows)).collect(),
            did,
        }))
    }

    /// Opens what `lead` printed in the `conversation` with this number, or in the one that goes on, or in
    /// the last one if none does.
    ///
    /// # Errors
    ///
    /// Fails if there is no such project, group, or conversation, and if its log cannot be opened.
    pub(crate) async fn read_lead_log(
        &self,
        lead: LeadKey,
        conversation: Option<u32>,
    ) -> Result<Text, Error> {
        self.find_registered(&lead).await?;
        self.blocking(move |this| {
            let kept = conversations(&this.0.nook, &lead)?;
            let Some(last) = kept.last() else {
                return Err(no_talk(&lead, &Record::default()));
            };
            // Something of a start that failed can be left with a later number. The logs can be read
            // also if the record cannot.
            let goes_on = || {
                let mut record = Record::read(&this.0.nook.lead_record(&lead)).ok()?;
                record.take_back();
                record.talk.map(|talk| talk.number)
            };
            let number = conversation.or_else(goes_on).unwrap_or(*last);
            if !kept.contains(&number) {
                let numbers: Vec<_> = kept.iter().map(u32::to_string).collect();
                return Err(Error::other(format!(
                    "there is no conversation {number} with the lead of this {}, only {}",
                    lead.kind(),
                    numbers.join(", ")
                )));
            }
            let logs = this.0.nook.lead_conversation(&lead, number);
            let log = task_log::agent_stdout(&logs);
            if is_gone(&log) == Ok(true) {
                return Err(Error::other(format!(
                    "there is no log of the conversation {number}; either the program of the lead \
                     never started in it, or somebody deleted the log"
                )));
            }
            Text::of_file(&log, 0, u64::MAX)
        })
        .await
    }
}

#[expect(clippy::needless_pass_by_value, reason = "for `map_err`")]
fn not_cleared(error: Error) -> Error {
    let error = describe(&error);
    Error::other(format!("the conversation was not cleared: {error}"))
}

/// The status of `lead`, that of `owner`, if nobody can tell how it stands, because of `error`.
fn unknown(lead: &LeadKey, owner: Owner, error: String) -> LeadStatus {
    LeadStatus {
        of: lead.clone(),
        label: owner.label,
        reads: owner.projects,
        state: None,
        lead: None,
        plans: Vec::new(),
        cleared: Vec::new(),
        ends: Vec::new(),
        error: Some(error),
    }
}

/// The error for whoever wants to know something of a conversation with `lead`, while the `record` has
/// none.
pub(super) fn no_talk(lead: &LeadKey, record: &Record) -> Error {
    let (kind, command) = (lead.kind(), lead.command());
    Error::other(if record.last == 0 {
        format!("nobody has talked with the lead of this {kind} yet; `{command}` does")
    } else {
        format!(
            "the last conversation with the lead of this {kind} was cleared; `{command}` begins a new \
             one"
        )
    })
}

#[cfg(test)]
mod tests;
