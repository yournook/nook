//! Talking with the lead of a project or a group, see [`crate::lead`].
//!
//! `lead/run.rs` runs the program, `lead/hear.rs` answers what its hook tells, `lead/copies.rs` looks
//! after its copies, `lead/kept.rs` lists, clears and reads conversations, and `lead/left.rs` looks
//! after the leads of an earlier daemon, and after those whose project or group is another one or gone.
//! `lead/add_task.rs` makes a task for a lead, `lead/plan.rs` keeps the plans that one drafts and adds
//! them, `lead/issues.rs` does that for what one suggests from issues, `lead/small.rs` takes the small
//! steps of a lead for tasks that stopped, `lead/wake.rs` wakes one if a person wants that, and
//! `lead/marks.rs` tells the clients that follow the projects how the leads stand. Whoever changes the record, a copy, or the plans
//! of a lead holds its [`Seat::alone`]. Nothing here waits for that while it holds `running`.

mod add_task;
mod by_itself;
mod copies;
#[cfg(test)]
mod fixture;
mod hear;
mod issues;
mod kept;
mod left;
mod marks;
mod plan;
mod run;
mod small;
mod wake;

pub(super) use by_itself::ensure_may_add;
pub(super) use issues::{NOT_OPEN, is_task_already};
pub(super) use marks::Marks;

use self::plan::To;
use std::sync::Arc;

use tokio::runtime::Handle;
use tokio::sync::oneshot;

use super::Scheduler;
use crate::Error;
use crate::error::describe;
use crate::lead::copy::changes;
use crate::lead::key::LeadKey;
use crate::lead::program::Program;
use crate::lead::protocol::{Lead, LeadChange, LeadCopy};
use crate::lead::record::{Copied, Known, Record};
use crate::lead::seat::{Alone, Seat};
use crate::project::Registry;
use crate::recovery;
use crate::terminal::{Attachment, TerminalSize};

/// What a person is told whose lead got a message and says nothing of that through its hook.
const SILENT: &str = "Nook hears nothing from the lead of your messages, perhaps because its settings \
                      or its `interactive_args` turn off all hooks, or because you have not trusted \
                      the hooks of Nook in Codex. So it can make no tasks, its copy of the repository \
                      is not brought up to date before a message, and what it changes can be found \
                      only when its program has ended.";

/// The same if that was so with the last program, and this one can still say something.
const WAS_SILENT: &str = "Nook heard nothing from an earlier program of the lead of your messages, \
                          perhaps because it ended at a question at its start, because its settings \
                          or its `interactive_args` turn off all hooks, or because you have not \
                          trusted the hooks of Nook in Codex. If that is still so, the lead can make \
                          no tasks, its copy of the repository is not brought up to date before a \
                          message, and what it changes can be found only when its program has ended.";

impl Scheduler {
    /// Starts `lead` unless its program runs, and returns it once a client can attach. It goes on in
    /// its last conversation if it can. If the program is about to end, this waits for that.
    ///
    /// # Errors
    ///
    /// Fails if there is no such project or group, and if the program does not run and cannot start:
    /// the project is stopped, no agent can be the lead, no copy of a repository can be made, or the
    /// daemon ends.
    pub async fn start_lead(&self, lead: LeadKey) -> Result<Lead, Error> {
        self.find_registered(&lead).await?;
        let seat = self.0.leads.seat(&lead);
        loop {
            let (alone, program) = settled(&seat).await;
            let Some(program) = program else {
                let (tell, told) = oneshot::channel();
                let runs = self.clone().run_lead(lead, seat, alone, tell, None);
                self.0.leads.run(runs)?;
                // Without an answer, the daemon has ended it.
                return told.await.unwrap_or_else(|_| Err(Error::daemon_stopping()));
            };
            // It can have come to its end right now.
            if program.stays() {
                return self.show(lead, alone, Some(program)).await;
            }
        }
    }

    /// `lead` as it is now, or as it was when its program ended. If that is just ending, this waits
    /// until everything about it is known.
    ///
    /// # Errors
    ///
    /// Fails if there is no such project or group, if nobody has talked with its lead yet, and if what
    /// is known of it cannot be read.
    pub async fn show_lead(&self, lead: LeadKey) -> Result<Lead, Error> {
        self.find_registered(&lead).await?;
        let (alone, program) = settled(&self.0.leads.seat(&lead)).await;
        self.show(lead, alone, program).await
    }

    /// Attaches a client to the terminal of `lead`, as [`attach`](Self::attach) does for a task.
    ///
    /// # Errors
    ///
    /// Fails if there is no such project or group, and if the program of its lead does not run.
    pub async fn attach_lead(
        &self,
        lead: LeadKey,
        size: TerminalSize,
    ) -> Result<Attachment, Error> {
        self.find_registered(&lead).await?;
        let seat = self.0.leads.seat(&lead);
        let not_there = Error::other(format!(
            "the lead of this {} does not run; `{}` starts it again",
            lead.kind(),
            lead.command()
        ));
        let attached = seat.program().and_then(|program| {
            let attachment = program.attach(size)?;
            // Somebody has seen its answer now, and what there was to say.
            self.note_soon(lead, seat, program);
            Some(attachment)
        });
        attached.ok_or(not_there)
    }

    async fn find_registered(&self, lead: &LeadKey) -> Result<(), Error> {
        let lead = lead.clone();
        self.blocking(move |this| lead.owner(&Registry::load(&this.0.nook)?).map(drop))
            .await
    }

    async fn show(
        &self,
        lead: LeadKey,
        alone: Alone,
        program: Option<Arc<Program>>,
    ) -> Result<Lead, Error> {
        self.blocking(move |this| {
            let _alone = alone;
            let mut record = Record::read(&this.0.nook.lead_record(&lead))?;
            // A start that failed can still be there, such as after the disk was full.
            record.take_back();
            this.lead_of(&lead, &record, program.as_deref())
        })
        .await
    }

    /// What a client gets of `lead` with this `record`. `program` is the one that runs.
    fn lead_of(
        &self,
        lead: &LeadKey,
        record: &Record,
        program: Option<&Program>,
    ) -> Result<Lead, Error> {
        let talk = { record.talk.as_ref() }.filter(|_| !record.is_removed);
        let talk = talk.ok_or_else(|| kept::no_talk(lead, record))?;
        let copies: Vec<_> = { talk.projects.iter() }
            .map(|known| copy_of(known, record.copies.get(&known.name)))
            .collect();
        let mut said = program.map_or_else(Vec::new, |program| program.said.clone());
        // The record of one that is about to start still has them.
        let news: Vec<_> = { record.said.iter() }
            .filter(|it| !said.contains(it))
            .cloned()
            .collect();
        said.extend(news);
        said.extend(self.0.leads.wakes().troubles(lead));
        said.extend({ program.and_then(Program::doubt) }.map(str::to_owned));
        said.extend(copies.iter().filter_map(|copy| match (&copy.why, lead) {
            (Some(why), LeadKey::Project(_)) => Some(why.clone()),
            (Some(why), LeadKey::Group(_)) => Some(format!("{}: {why}", copy.label)),
            (None, _) => None,
        }));
        let silence = if program.is_some_and(Program::is_silent) {
            Some(SILENT)
        } else if record.is_silent && !program.is_some_and(Program::hears_messages) {
            Some(WAS_SILENT)
        } else {
            None
        };
        said.extend(silence.map(str::to_owned));
        // The person can talk without knowing them.
        let changes = changes(&self.0.nook, lead, talk.number).unwrap_or_else(|error| {
            said.push(format!(
                "Nook cannot tell now what the lead has changed: {}.",
                describe(&error)
            ));
            Vec::new()
        });
        let tasks = self.tasks_of_lead(lead, talk.number, &talk.projects, &mut said);
        said.extend(self.suggestions_that_wait(lead, talk.number, To::Person));
        let did = self.all_done_by(lead, record, (talk.number, &talk.projects), &mut said);
        // Asked each time, because it can end by itself or by the hand of the person.
        let ran = talk.process.as_ref().filter(|_| program.is_none());
        let still_runs = ran.and_then(|ran| {
            let looks = recovery::lead::look_left(&self.0.nook, lead, ran);
            Handle::current().block_on(looks)
        });
        let changes = changes.into_iter();
        Ok(Lead {
            may: Registry::load(&self.0.nook)?.lead_may(lead),
            did,
            conversation: talk.number,
            still_runs,
            agent: talk.agent.clone(),
            copies,
            is_running: program.is_some(),
            said,
            plans: self.plans_that_wait(lead, record),
            can_make_tasks: silence.is_none() && !program.is_some_and(Program::may_miss),
            changes: { changes.map(|it| LeadChange::new(it, &talk.projects)) }.collect(),
            tasks,
        })
    }
}

/// What a client gets of the copy of a project, of which this is recorded.
fn copy_of(known: &Known, copied: Option<&Copied>) -> LeadCopy {
    let missing = copied.and_then(|it| it.missing.as_ref());
    LeadCopy {
        project: known.name.clone(),
        label: known.label.clone(),
        branch: copied.map_or_else(String::new, |it| it.branch.clone()),
        commit: copied.and_then(Copied::commit).map(str::to_owned),
        why: missing.map_or_else(
            || copied.and_then(|it| it.behind.clone()),
            |why| Some(format!("The lead cannot read it now: {why}.")),
        ),
    }
}

/// Waits until nobody else has something to do with the lead of `seat` and no program of it is about
/// to end, and returns the one that runs.
async fn settled(seat: &Seat) -> (Alone, Option<Arc<Program>>) {
    loop {
        let alone = seat.alone().await;
        match seat.program() {
            Some(program) if program.is_ending() => {
                // Whoever ends it needs this.
                drop(alone);
                program.until_over().await;
            }
            program => return (alone, program),
        }
    }
}

#[cfg(test)]
mod tests;
