//! What the hook of a lead tells, and what Nook answers.
//!
//! The program waits for the answer, so nothing here waits for the end of the program. If the lead
//! must not go on, its end begins, the answer goes out at once, and whoever runs it does the rest.
//!
//! A hook that takes too long gives up, and the program goes on without the answer. What it asked
//! for is still done to its end, with [`Seat::alone`] held.

use std::sync::Arc;

use super::Scheduler;
use crate::Error;
use crate::branch::resolve_branch;
use crate::config::load_project;
use crate::error::describe;
use crate::lead::copy::Settled;
use crate::lead::program::Program;
use crate::lead::record::Record;
use crate::lead::seat::{Alone, Seat};
use crate::lead::told::Told;
use crate::operation::{Answer, Message, Said, unknown_secret};
use crate::project::ProjectName;
use crate::protocol::Response;

/// Why the copy stays as it is while the lead works, in the words for the lead.
const STILL_WORKED: &str = "Your copy was not brought up to date for this message, because, as \
                            far as Nook could tell, you were still working when it came.";

impl Scheduler {
    /// Takes in what the agent with the hook secret `secret` tells, and answers it: a lead, or that
    /// of a task as [`hear_agent`](Self::hear_agent) does.
    ///
    /// # Errors
    ///
    /// Fails if no agent that runs now has this secret.
    pub(crate) async fn hear(&self, secret: String, message: Message) -> Result<Response, Error> {
        let Some((project, seat, program)) = self.0.leads.with_secret(&secret) else {
            let answer = self.hear_agent(secret, message).await?;
            return Ok(Response::OperationAnswered(answer));
        };
        let heard = program.hear(&message).ok_or_else(unknown_secret)?;
        match message.said {
            Said::Prompted => {
                let alone = alone_with(&seat, &program)
                    .await
                    .ok_or_else(unknown_secret)?;
                let text = self.blocking(move |this| {
                    let _alone = alone;
                    this.before_message(&project, &program, heard.worked)
                });
                return Ok(Response::PromptAnswered { text: text.await });
            }
            Said::Ends { .. } => {
                // Without it, the program is over, and whoever ran it looks at the copy.
                if let Some(alone) = alone_with(&seat, &program).await {
                    self.blocking(move |this| {
                        let _alone = alone;
                        this.after_turn(&project, &program);
                    })
                    .await;
                }
                return Ok(Response::OperationAnswered(Answer::Allow));
            }
            // The copy waits for the next message, because the lead can go on at once.
            Said::Interrupted
            | Said::Asks { .. }
            | Said::Started
            | Said::Notifies { .. }
            | Said::Ended { .. } => {}
        }
        if heard.is_news {
            // The program does not wait for that.
            self.note_soon(project, seat, Arc::clone(&program));
        }
        let answer = match &message.said {
            Said::Asks { operation, .. } => program.answer(operation),
            _ => Answer::Allow,
        };
        Ok(Response::OperationAnswered(answer))
    }

    /// Records what is known of the conversation of `program`, once nobody else has something to do
    /// with its lead. If the daemon ends before that, the end of the program is recorded with it.
    pub(super) fn note_soon(&self, project: ProjectName, seat: Arc<Seat>, program: Arc<Program>) {
        let this = self.clone();
        let _ = self.0.leads.run(async move {
            if let Some(alone) = alone_with(&seat, &program).await {
                this.blocking(move |this| {
                    let _alone = alone;
                    this.note_conversation(&project, &program);
                })
                .await;
            }
        });
    }

    /// Records what is known of the conversation.
    fn note_conversation(&self, project: &ProjectName, program: &Program) {
        if let Err(error) = self.read_lead(project, program) {
            // It is recorded again at the end, and a program that ends without one is looked for.
            tracing::error!(
                project = project.as_str(),
                error = describe(&error),
                "could not record the conversation of a lead"
            );
        }
    }

    /// The record of the lead of `project`, which has what is known of its conversation now, and the
    /// number of that.
    fn read_lead(&self, project: &ProjectName, program: &Program) -> Result<(Record, u32), Error> {
        let file = self.0.nook.lead_record(project);
        let mut record = Record::read(&file)?;
        program.take_told(&mut record.said);
        let talk = record.talk.as_mut().ok_or_else(|| {
            Error::other(format!("the conversation is gone from {}", file.display()))
        })?;
        program.note(talk);
        let number = talk.number;
        // Now and not only at its end, which a daemon that is killed does not record.
        record.is_silent &= !program.is_heard();
        record.write(&file)?;
        Ok((record, number))
    }

    /// Looks at the copy before the lead reads a message, brings it up to date unless the lead
    /// `worked` when that came, and returns what the lead is told with it. The program ends if it must
    /// not go on in the copy.
    fn before_message(&self, project: &ProjectName, program: &Program, worked: bool) -> String {
        { self.try_before_message(project, program, worked) }
            .unwrap_or_else(|error| end_because_of(program, &error))
    }

    fn try_before_message(
        &self,
        project: &ProjectName,
        program: &Program,
        worked: bool,
    ) -> Result<String, Error> {
        let (mut record, number) = self.read_lead(project, program)?;
        let copy = self.private_copy(project);
        let mut said = Vec::new();
        if worked {
            said.push(STILL_WORKED.to_owned());
        } else {
            let latest = load_project(&self.0.nook, project).and_then(|(project, loaded)| {
                let branch = loaded.base_branch().to_owned();
                let commit = resolve_branch(&project.git_dir, &branch)?;
                Ok((project.git_dir, branch, commit))
            });
            let settled = match latest {
                Ok((git_dir, branch, commit)) => {
                    let settled = copy.settle(&mut record, number, &git_dir, Some(&commit))?;
                    if settled.commit == Some(commit) {
                        record.branch = branch;
                    }
                    settled
                }
                Err(error) => {
                    let git_dir = &program.project.git_dir;
                    let settled = copy.settle(&mut record, number, git_dir, None)?;
                    let behind = format!(
                        "The copy that the lead reads was not brought up to date, because Nook \
                         could not find out what the last commit is: {}.",
                        describe(&error)
                    );
                    Settled {
                        behind: Some(behind),
                        ..settled
                    }
                }
            };
            record.behind.clone_from(&settled.behind);
            self.note_settled(project, &mut record, &settled)?;
            said.extend(settled.said);
            said.extend(settled.behind);
        }
        let changes = copy.changes(number)?;
        let tasks = self.tasks_of_lead(project, number, &mut said);
        let told = Told {
            project: program.project.display_name.as_str(),
            copy: &self.0.nook.lead_copy(project),
            branch: &record.branch,
            commit: record.commit(),
            said: &said,
            changes: &changes,
            tasks: &tasks,
        };
        Ok(told.text())
    }

    /// Looks at the copy at the end of a turn. The program ends if it must not go on there.
    fn after_turn(&self, project: &ProjectName, program: &Program) {
        let look = || {
            let (mut record, number) = self.read_lead(project, program)?;
            let copy = self.private_copy(project);
            let settled = copy.settle(&mut record, number, &program.project.git_dir, None)?;
            self.note_settled(project, &mut record, &settled)
        };
        if let Err(error) = look() {
            end_because_of(program, &error);
        }
    }

    /// Records what a look at the copy has `settled` while the program runs.
    ///
    /// # Errors
    ///
    /// Fails if the program must not go on.
    fn note_settled(
        &self,
        project: &ProjectName,
        record: &mut Record,
        settled: &Settled,
    ) -> Result<(), Error> {
        for sentence in &settled.said {
            record.say(sentence);
        }
        record.write(&self.0.nook.lead_record(project))?;
        match settled.replaced {
            Some(why) => Err(Error::other(why)),
            None => Ok(()),
        }
    }
}

/// Waits until nobody else has something to do with the lead of `seat`. `None` if `program` is over
/// or about to end by then.
pub(super) async fn alone_with(seat: &Seat, program: &Arc<Program>) -> Option<Alone> {
    let alone = seat.alone().await;
    let is_it = seat.program().is_some_and(|it| Arc::ptr_eq(&it, program));
    (is_it && !program.is_ending()).then_some(alone)
}

/// Ends `program`, which must not go on because of `error`, and returns why, as the person gets it.
/// This does not wait for the end.
fn end_because_of(program: &Program, error: &Error) -> String {
    let why = format!(
        "Nook ended the program of the lead, because {}.",
        describe(error)
    );
    program.stop(&why);
    why
}

#[cfg(test)]
mod tests;
