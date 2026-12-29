//! Talking with the lead of a project, see [`crate::lead`].
//!
//! `lead/run.rs` runs the program, `lead/hear.rs` answers what its hook tells, `lead/kept.rs` lists,
//! clears and reads conversations, and `lead/left.rs` looks after the leads of an earlier daemon and
//! of removed projects. `lead/add_task.rs` makes a task for a lead. Whoever changes the record or the
//! copy of a lead holds its [`Seat::alone`]. Nothing here waits for that while it holds `running`.

mod add_task;
#[cfg(test)]
mod fixture;
mod hear;
mod kept;
mod left;
mod run;

use std::sync::Arc;

use tokio::runtime::Handle;
use tokio::sync::oneshot;

use super::Scheduler;
use crate::Error;
use crate::error::describe;
use crate::lead::copy::PrivateCopy;
use crate::lead::program::Program;
use crate::lead::protocol::{Lead, LeadChange};
use crate::lead::record::Record;
use crate::lead::seat::{Alone, Seat};
use crate::project::{ProjectName, Registry};
use crate::recovery;
use crate::terminal::{Attachment, TerminalSize};

/// What a person is told whose lead got a message and says nothing through its hook.
const SILENT: &str = "Nook hears nothing from the lead, perhaps because its settings or its \
                      `interactive_args` turn off all hooks. So it can make no tasks, its copy of \
                      the repository is not brought up to date before a message, and what it \
                      changes is found only when its program has ended.";

/// The same if that was so with the last program, and this one can still say something.
const WAS_SILENT: &str = "Nook heard nothing from an earlier program of the lead, perhaps because it \
                          ended at a question at its start, or because its settings or its \
                          `interactive_args` turn off all hooks. If they still do, the lead can make no tasks, its copy of the repository is not \
                          brought up to date before a message, and what it changes is found only \
                          when its program has ended.";

impl Scheduler {
    /// Starts the lead of `project` unless its program runs, and returns it once a client can
    /// attach. It goes on in its last conversation if it can. If the program is about to end, this
    /// waits for that.
    ///
    /// # Errors
    ///
    /// Fails if there is no such project, and if the program does not run and cannot start: the
    /// project is stopped, no agent can be the lead, its copy of the repository cannot be made, or
    /// the daemon ends.
    pub async fn start_lead(&self, project: ProjectName) -> Result<Lead, Error> {
        self.find_registered(&project).await?;
        let seat = self.0.leads.seat(&project);
        loop {
            let (alone, program) = settled(&seat).await;
            let Some(program) = program else {
                let (tell, told) = oneshot::channel();
                let runs = self.clone().run_lead(project, seat, alone, tell);
                self.0.leads.run(runs)?;
                // Without an answer, the daemon has ended it.
                return told.await.unwrap_or_else(|_| Err(Error::daemon_stopping()));
            };
            // It can have come to its end right now.
            if program.stays() {
                return self.show(project, alone, Some(program)).await;
            }
        }
    }

    /// The lead of `project` as it is now, or as it was when its program ended. If that is just
    /// ending, this waits until everything about it is known.
    ///
    /// # Errors
    ///
    /// Fails if there is no such project, if nobody has talked with its lead yet, and if what is
    /// known of it cannot be read.
    pub async fn show_lead(&self, project: ProjectName) -> Result<Lead, Error> {
        self.find_registered(&project).await?;
        let (alone, program) = settled(&self.0.leads.seat(&project)).await;
        self.show(project, alone, program).await
    }

    /// Attaches a client to the terminal of the lead of `project`, as
    /// [`attach`](Self::attach) does for a task.
    ///
    /// # Errors
    ///
    /// Fails if there is no such project, and if the program of its lead does not run.
    pub async fn attach_lead(
        &self,
        project: ProjectName,
        size: TerminalSize,
    ) -> Result<Attachment, Error> {
        self.find_registered(&project).await?;
        let seat = self.0.leads.seat(&project);
        let attached = seat.program().and_then(|program| {
            let attachment = program.attach(size)?;
            // Somebody has seen its answer now, and what there was to say.
            self.note_soon(project, seat, program);
            Some(attachment)
        });
        attached.ok_or_else(|| {
            Error::other("the lead of this project does not run; `nook lead` starts it again")
        })
    }

    async fn find_registered(&self, project: &ProjectName) -> Result<(), Error> {
        let project = project.clone();
        self.blocking(move |this| {
            Registry::load(&this.0.nook)?
                .find_by_name(&project)
                .map(drop)
        })
        .await
    }

    async fn show(
        &self,
        project: ProjectName,
        alone: Alone,
        program: Option<Arc<Program>>,
    ) -> Result<Lead, Error> {
        self.blocking(move |this| {
            let _alone = alone;
            let record = Record::read(&this.0.nook.lead_record(&project))?;
            this.lead_of(&project, &record, program.as_deref())
        })
        .await
    }

    /// What a client gets of the lead of `project` with this `record`. `program` is the one that
    /// runs.
    fn lead_of(
        &self,
        project: &ProjectName,
        record: &Record,
        program: Option<&Program>,
    ) -> Result<Lead, Error> {
        let talk = { record.talk.as_ref() }.filter(|_| !record.is_removed);
        let talk = talk.ok_or_else(|| kept::no_talk(record))?;
        let mut said = program.map_or_else(Vec::new, |program| program.said.clone());
        // The record of one that is about to start still has them.
        let news: Vec<_> = { record.said.iter() }
            .filter(|it| !said.contains(it))
            .cloned()
            .collect();
        said.extend(news);
        said.extend(record.behind.clone());
        let silence = if program.is_some_and(Program::is_silent) {
            Some(SILENT)
        } else if record.is_silent && !program.is_some_and(Program::is_heard) {
            Some(WAS_SILENT)
        } else {
            None
        };
        said.extend(silence.map(str::to_owned));
        // The person can talk without knowing them.
        let changes = self.private_copy(project).changes(talk.number);
        let changes = changes.unwrap_or_else(|error| {
            said.push(format!(
                "Nook cannot tell now what the lead has changed: {}.",
                describe(&error)
            ));
            Vec::new()
        });
        let tasks = self.tasks_of_lead(project, talk.number, &mut said);
        // Asked each time, because it can end by itself or by the hand of the person.
        let ran = talk.process.as_ref().filter(|_| program.is_none());
        let still_runs = ran.and_then(|ran| {
            let looks = recovery::lead::look_left(&self.0.nook, project, ran);
            Handle::current().block_on(looks)
        });
        Ok(Lead {
            conversation: talk.number,
            still_runs,
            agent: talk.agent.clone(),
            branch: record.branch.clone(),
            commit: record.commit().map(str::to_owned),
            is_running: program.is_some(),
            said,
            can_make_tasks: silence.is_none(),
            changes: changes.into_iter().map(LeadChange::from).collect(),
            tasks,
        })
    }

    /// The copy of the repository that the lead of `project` reads. Git gets the environment of the
    /// daemon, and not the `[env]` of the project.
    fn private_copy<'a>(&'a self, project: &'a ProjectName) -> PrivateCopy<'a> {
        PrivateCopy {
            nook: &self.0.nook,
            project,
            environment: &self.0.environment,
        }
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
