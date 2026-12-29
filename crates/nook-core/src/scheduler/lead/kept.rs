//! The conversations with a lead: how they stand, clearing one, and reading it.

use std::time::Duration;

use tokio::sync::oneshot;
use tokio::time::{Instant, timeout_at};

use super::{Scheduler, settled};
use crate::Error;
use crate::error::describe;
use crate::lead::decide::at_rest;
use crate::lead::program::Program;
use crate::lead::protocol::{ClearedLead, LeadChange, LeadStatus};
use crate::lead::record::Record;
use crate::project::{Project, ProjectName, Registry};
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
    /// The leads of all projects, sorted by the names of the projects. What is wrong with one is said
    /// there and hides no other, and one that Nook has something to do with for long holds up no other.
    ///
    /// # Errors
    ///
    /// Fails if nobody can tell which projects there are.
    pub async fn leads(&self) -> Result<Vec<LeadStatus>, Error> {
        let registry = self.blocking(|this| Registry::load(&this.0.nook)).await?;
        let until = Instant::now() + PATIENCE;
        let mut leads = Vec::new();
        for project in registry.projects() {
            let label = registry.label(&project);
            let seat = self.0.leads.seat(&project.name);
            let Ok((alone, program)) = timeout_at(until, settled(&seat)).await else {
                let busy = "Nook has something to do with this lead now; try it again in a moment";
                leads.push(unknown(&project, label, busy.to_owned()));
                continue;
            };
            let status = self.blocking(move |this| {
                let _alone = alone;
                this.status_of(&project, label, program.as_deref())
            });
            leads.push(status.await);
        }
        leads.sort_by(|one, other| one.project.as_str().cmp(other.project.as_str()));
        Ok(leads)
    }

    /// How the lead of `project` stands, whose `program` runs if there is one.
    fn status_of(&self, project: &Project, label: String, program: Option<&Program>) -> LeadStatus {
        let name = &project.name;
        let read = || {
            let record = Record::read(&self.0.nook.lead_record(name))?;
            let talk = record.talk.as_ref().filter(|_| !record.is_removed);
            let lead = { talk.map(|_| self.lead_of(name, &record, program)) }.transpose()?;
            let mut cleared = self.private_copy(name).conversations()?;
            cleared.retain(|number| talk.is_none_or(|talk| talk.number != *number));
            let state = match program {
                Some(program) => program.shown(),
                None => at_rest(talk.is_some_and(|talk| talk.is_answered)),
            };
            Ok::<_, Error>((state, lead, cleared))
        };
        match read() {
            Ok((state, lead, cleared)) => LeadStatus {
                project: name.clone(),
                label,
                state: Some(state),
                lead,
                cleared,
                error: None,
            },
            Err(error) => unknown(project, label, describe(&error)),
        }
    }

    /// Ends the conversation with the lead of `project` for good, so that the next talk begins a new
    /// one. Its program ends, also if it works. What was said and changed is kept. This goes on to its
    /// end if the client is gone.
    ///
    /// # Errors
    ///
    /// Fails if there is no such project or no conversation, and if what the lead has changed could
    /// not be kept. The conversation is not cleared then.
    pub async fn clear_lead(&self, project: ProjectName) -> Result<ClearedLead, Error> {
        let (tell, told) = oneshot::channel();
        let this = self.clone();
        self.0.leads.run(async move {
            let _ = tell.send(this.try_clear_lead(project).await);
        })?;
        told.await.unwrap_or_else(|_| Err(Error::daemon_stopping()))
    }

    async fn try_clear_lead(&self, project: ProjectName) -> Result<ClearedLead, Error> {
        self.find_registered(&project).await?;
        let seat = self.0.leads.seat(&project);
        let mut wanted = None;
        loop {
            let (alone, program) = settled(&seat).await;
            if program.is_none() {
                self.stop_left(&project).await.map_err(not_cleared)?;
            }
            let (name, runs) = (project.clone(), program.clone());
            let step = self.blocking(move |this| {
                let _alone = alone;
                this.clear_step(&name, runs.as_deref(), wanted)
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

    /// Clears the conversation of `name`, or ends its `program` if that runs. Only the conversation
    /// `wanted` is cleared, if it is known by now.
    fn clear_step(
        &self,
        name: &ProjectName,
        program: Option<&Program>,
        wanted: Option<u32>,
    ) -> Result<Step, Error> {
        let file = self.0.nook.lead_record(name);
        let mut record = Record::read(&file)?;
        let talk = record.talk.as_ref().filter(|_| !record.is_removed);
        let number = talk.ok_or_else(|| no_talk(&record))?.number;
        if wanted.is_some_and(|wanted| wanted != number) {
            return Err(Error::other(
                "somebody else has just cleared this conversation, and a new one has begun",
            ));
        }
        if let Some(program) = program {
            program.stop(CLEARED);
            return Ok(Step::Ends(number));
        }
        let copy = self.private_copy(name);
        copy.take_out(&mut record, number).map_err(not_cleared)?;
        let changes = copy.changes(number)?;
        let mut said = std::mem::take(&mut record.said);
        // Also if its last answer was not complete.
        said.retain(|it| !it.starts_with(CLEARED));
        record.talk = None;
        record.write(&file)?;
        let tasks = self.tasks_of_lead(name, number, &mut said);
        Ok(Step::Cleared(ClearedLead {
            conversation: number,
            tasks,
            said,
            changes: changes.into_iter().map(LeadChange::from).collect(),
        }))
    }

    /// Opens what the lead of `project` printed in the `conversation` with this number, or in the
    /// last one.
    ///
    /// # Errors
    ///
    /// Fails if there is no such project or conversation, and if its log cannot be opened.
    pub(crate) async fn read_lead_log(
        &self,
        project: ProjectName,
        conversation: Option<u32>,
    ) -> Result<Text, Error> {
        self.find_registered(&project).await?;
        self.blocking(move |this| {
            let kept = this.private_copy(&project).conversations()?;
            let Some(last) = kept.last() else {
                return Err(no_talk(&Record::default()));
            };
            let number = conversation.unwrap_or(*last);
            if !kept.contains(&number) {
                let kept: Vec<_> = kept.iter().map(u32::to_string).collect();
                return Err(Error::other(format!(
                    "there is no conversation {number} with the lead of this project, only {}",
                    kept.join(", ")
                )));
            }
            let logs = this.0.nook.lead_conversation(&project, number);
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

/// The status of the lead of `project` if nobody can tell how it stands, because of `error`.
fn unknown(project: &Project, label: String, error: String) -> LeadStatus {
    LeadStatus {
        project: project.name.clone(),
        label,
        state: None,
        lead: None,
        cleared: Vec::new(),
        error: Some(error),
    }
}

/// The error for whoever wants to know something of a conversation, while the `record` has none.
pub(super) fn no_talk(record: &Record) -> Error {
    Error::other(if record.last == 0 {
        "nobody has talked with the lead of this project yet; `nook lead` does"
    } else {
        "the last conversation with the lead of this project was cleared; `nook lead` begins a new \
         one"
    })
}

#[cfg(test)]
mod tests;
