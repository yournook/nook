//! What the hook of a lead tells, and what Nook answers.
//!
//! The program waits for the answer, so nothing here waits for the end of the program. If the lead
//! must not go on, its end begins, the answer goes out at once, and whoever runs it does the rest.
//!
//! A hook that takes too long gives up, and the program goes on without the answer. So a lead that got a
//! message is answered in time also if its copies are not up to date by then, and is told which ones are
//! not. What Nook does at that moment is still done to its end, with [`Seat::alone`] held.

use std::pin::pin;
use std::sync::{Arc, Mutex, PoisonError};

use tokio::time::{Instant, timeout_at};

use super::Scheduler;
use super::plan::To;
use crate::Error;
use crate::error::describe;
use crate::lead::copy::{LOOK_LIMIT, Settled, changes};
use crate::lead::key::LeadKey;
use crate::lead::program::Program;
use crate::lead::protocol::label_of;
use crate::lead::record::{Known, Record};
use crate::lead::seat::{Alone, Seat};
use crate::lead::suggest::{Choice, choice};
use crate::lead::told::Told;
use crate::operation::{Answer, Message, Said, unknown_secret};
use crate::protocol::Response;

/// Why the copies stay as they are while the lead works, in the words for the lead.
const STILL_WORKED: &str = "What you read was not brought up to date for this message, because, as \
                            far as Nook could tell, you were still working when it came.";

/// Why a copy may not have the last commit if its turn has not come yet.
const NO_TIME: &str = "Nook has not looked yet whether there is a later commit than this one, because \
                       that took too long for this message.";

/// What a lead is told with a message that came while Nook was not done with an earlier one.
const STILL_BUSY: &str = "Nook is still busy with the copies that you read, or with tasks that it adds, \
                          which took too long for this message. So what you read there can be old, and can change meanwhile.";

/// What a lead is told if the person may have typed numbers and Nook has not looked for them in its list.
pub(super) const NOT_CHOSEN: &str = "If the person has chosen tasks of your list with this message, Nook has added \
                          none, and you never make them yourself: tell the person to type only the \
                          numbers again after your answer, such as `1 3`.";

/// What a lead is told while Nook adds what the person has chosen, or is about to.
pub(super) const ADDS: &str = "The person has chosen tasks of your list with this message, and Nook is adding them \
                    right now. Never make them yourself. Tell the person that `nook lead status` names \
                    those that are made.";

/// What a lead is told with the message that Nook itself has started its program with.
pub(super) const WOKEN: &str = "This message is from Nook and not from the person, who has let you do what it says \
                     without being asked. So the list of tasks or the steps for stopped tasks that it asks \
                     for are wanted. Nothing else is: the person has asked for no other task and no \
                     plan.";

/// What a lead is told if there is no time to wait for the rest.
type SoFar = Mutex<Option<String>>;

impl Scheduler {
    /// Takes in what the agent with the hook secret `secret` tells, and answers it: a lead, or that
    /// of a task as [`Hooks::hear`](crate::operation::Hooks::hear) does.
    ///
    /// # Errors
    ///
    /// Fails if no agent that runs now has this secret.
    pub(crate) async fn hear(&self, secret: String, message: Message) -> Result<Response, Error> {
        let Some((lead, seat, program)) = self.0.leads.with_secret(&secret) else {
            let answer = self.blocking(move |this| this.hooks().hear(&secret, message));
            return Ok(Response::OperationAnswered(answer.await?));
        };
        let heard = program.hear(&message).ok_or_else(unknown_secret)?;
        if let Some((wake, listed)) = heard.broken_off {
            let (of, number) = (lead.clone(), program.conversation);
            self.blocking(move |this| this.note_all_told(&of, number, &wake, &listed))
                .await;
        }
        match message.said {
            Said::Prompted => {
                // Before the person can type another line.
                let line = program.take_line();
                let choice = if program.made_woken().is_some() {
                    // It is the message of Nook.
                    Choice::Nothing
                } else {
                    choice(line.as_ref(), message.text.as_deref())
                };
                let until = Instant::now() + self.0.leads.message_limit();
                let Ok(alone) = timeout_at(until, alone_with(&seat, &program)).await else {
                    // Else a daemon that is killed would not know that the lead got a message.
                    self.note_soon(lead, seat, Arc::clone(&program));
                    let not_chosen = (choice != Choice::Nothing).then_some(NOT_CHOSEN);
                    let text: Vec<_> = [STILL_BUSY].into_iter().chain(not_chosen).collect();
                    let text = text.join("\n");
                    return Ok(Response::PromptAnswered { text });
                };
                let alone = alone.ok_or_else(unknown_secret)?;
                let so_far = Arc::new(SoFar::default());
                let tells = Arc::clone(&so_far);
                let mut looks = pin!(self.blocking(move |this| {
                    let _alone = alone;
                    this.before_message(&lead, &program, (heard.worked, &choice), until, &tells)
                }));
                if let Ok(text) = timeout_at(until, &mut looks).await {
                    return Ok(Response::PromptAnswered { text });
                }
                let so_far = { so_far.lock() }
                    .unwrap_or_else(PoisonError::into_inner)
                    .take();
                let text = match so_far {
                    Some(text) => text,
                    None => looks.await,
                };
                return Ok(Response::PromptAnswered { text });
            }
            Said::Ends => {
                // Without it, the program is over, and whoever ran it looks at the copies.
                if let Some(alone) = alone_with(&seat, &program).await {
                    self.blocking(move |this| {
                        let _alone = alone;
                        this.after_turn(&lead, &program);
                    })
                    .await;
                }
                return Ok(Response::OperationAnswered(Answer::Allow));
            }
            // The copies wait for the next message, because the lead can go on at once.
            Said::Interrupted
            | Said::Asks { .. }
            | Said::Started
            | Said::Notifies { .. }
            | Said::Ended { .. } => {}
        }
        if heard.is_news {
            // The program does not wait for that.
            self.note_soon(lead, seat, Arc::clone(&program));
        }
        let answer = match &message.said {
            Said::Asks { operation, .. } => program.answer(operation),
            _ => Answer::Allow,
        };
        Ok(Response::OperationAnswered(answer))
    }

    /// Records what is known of the conversation of `program`, once nobody else has something to do
    /// with its lead. If the daemon ends before that, the end of the program is recorded with it.
    pub(super) fn note_soon(&self, lead: LeadKey, seat: Arc<Seat>, program: Arc<Program>) {
        let this = self.clone();
        let _ = self.0.leads.run(async move {
            if let Some(alone) = alone_with(&seat, &program).await {
                this.blocking(move |this| {
                    let _alone = alone;
                    this.note_conversation(&lead, &program);
                })
                .await;
            }
        });
    }

    /// Records what is known of the conversation.
    fn note_conversation(&self, lead: &LeadKey, program: &Program) {
        if let Err(error) = self.read_lead(lead, program) {
            // It is recorded again at the end, and a program that ends without one is looked for.
            let error = describe(&error);
            tracing::error!(%lead, error, "could not record the conversation of a lead");
        }
    }

    /// The record of `lead`, which has what is known of its conversation now, the number of that, and
    /// the projects that it knows.
    fn read_lead(
        &self,
        lead: &LeadKey,
        program: &Program,
    ) -> Result<(Record, u32, Vec<Known>), Error> {
        let file = self.0.nook.lead_record(lead);
        let mut record = Record::read(&file)?;
        program.take_told(&mut record);
        let talk = record.talk.as_mut().ok_or_else(|| {
            Error::other(format!("the conversation is gone from {}", file.display()))
        })?;
        program.note(talk);
        let (number, knows) = (talk.number, talk.projects.clone());
        // Now and not only at its end, which a daemon that is killed does not record.
        record.is_silent &= !program.hears_messages();
        record.write(&file)?;
        Ok((record, number, knows))
    }

    /// Looks at the copies before the lead reads a message, brings them up to date unless the lead
    /// `worked` when that came, and returns what the lead is told with it. After `until`, no other copy
    /// is begun with, and `so_far` always has what there is to say if that is over in the middle of one.
    /// The person has made this `choice` with the message. The program ends if it must not go on.
    pub(super) fn before_message(
        &self,
        lead: &LeadKey,
        program: &Program,
        (worked, choice): (bool, &Choice),
        until: Instant,
        so_far: &SoFar,
    ) -> String {
        { self.try_before_message(lead, program, (worked, choice), until, so_far) }
            .unwrap_or_else(|error| end_because_of(program, &error))
    }

    fn try_before_message(
        &self,
        lead: &LeadKey,
        program: &Program,
        (worked, choice): (bool, &Choice),
        until: Instant,
        so_far: &SoFar,
    ) -> Result<String, Error> {
        let (mut record, number, knows) = self.read_lead(lead, program)?;
        // If nobody can tell, the lead still knows only what it was given.
        if let Ok(Some(why)) = self.why_over(lead, &record) {
            return Err(Error::other(why));
        }
        // Without a list that waits, a number is a message like any other.
        let has_list = || {
            let waits = self.suggestions_that_wait(lead, number, To::Lead);
            !waits.is_empty()
        };
        // Also while a copy is brought up to date, or the lead could make the tasks itself then.
        let of_choice = what_is_said_of(choice, worked, has_list);
        let of_nook = program.made_woken().map(|_| WOKEN);
        let of_choice = of_nook.or(of_choice).into_iter();
        let of_choice: Vec<_> = of_choice.map(str::to_owned).collect();
        if worked {
            // While it works, a command of the lead could say that a message has come.
            let said = vec![STILL_WORKED.to_owned()];
            return self.told(lead, program, &record, (number, &knows), (of_choice, said));
        }
        let names = knows.iter().map(|it| &it.name);
        let mut waiting: Vec<_> = names.clone().collect();
        let latest = self.look_up(names, until.min(Instant::now() + LOOK_LIMIT));
        let said = self.settle_each(lead, &mut record, number, &knows, |record, name| {
            if Instant::now() >= until {
                record.copy_mut(name).behind = Some(NO_TIME.to_owned());
                return Ok(Settled::default());
            }
            // Only for what is told if the time is over before this copy is done.
            let mut so_long = record.clone();
            for name in &waiting {
                so_long.copy_mut(name).behind = Some(NO_TIME.to_owned());
            }
            let now = format!(
                "Nook is bringing the copy of {} up to date right now, so what you read there can \
                 change meanwhile.",
                label_of(name, &knows)
            );
            let said = (of_choice.clone(), vec![now]);
            let told = self.told(lead, program, &so_long, (number, &knows), said)?;
            *so_far.lock().unwrap_or_else(PoisonError::into_inner) = Some(told);
            waiting.retain(|it| *it != name);
            if let Ok(latest) = &latest[name] {
                // Before the lead can read it: Nook may have known no rule of it when that started.
                program.forbid(&latest.loaded.config.forbid.own);
            }
            self.update_copy(lead, record, number, name, &latest[name], &program.projects)
        })?;
        let said = said.while_it_runs()?;
        let Choice::Numbers(numbers) = choice else {
            return self.told(lead, program, &record, (number, &knows), (of_choice, said));
        };
        let now = (of_choice, said.clone());
        let told = self.told(lead, program, &record, (number, &knows), now)?;
        *so_far.lock().unwrap_or_else(PoisonError::into_inner) = Some(told);
        let became = self.add_suggested(lead, number, numbers);
        for sentence in &became {
            record.say(sentence.as_str());
        }
        record.write(&self.0.nook.lead_record(lead))?;
        self.told(lead, program, &record, (number, &knows), (became, said))
    }

    /// What the lead is told now: what became of a choice of the person `first`, and what else is `said`.
    fn told(
        &self,
        lead: &LeadKey,
        program: &Program,
        record: &Record,
        (number, knows): (u32, &[Known]),
        (first, mut said): (Vec<String>, Vec<String>),
    ) -> Result<String, Error> {
        let nook = &self.0.nook;
        let tasks = self.tasks_of_lead(lead, number, knows, &mut said);
        said.extend(self.plan_news(lead, number, To::Lead));
        said.extend(self.suggestions_that_wait(lead, number, To::Lead));
        let told = Told {
            name: &program.name,
            is_group: lead.is_group(),
            copies: &nook.lead_copies(lead),
            projects: knows,
            record,
            first: &first,
            said: &said,
            changes: &changes(nook, lead, number)?,
            tasks: &tasks,
        };
        Ok(told.text())
    }

    /// Looks at the copies at the end of a turn. The program ends if it must not go on there.
    fn after_turn(&self, lead: &LeadKey, program: &Program) {
        let look = || {
            let (mut record, number, knows) = self.read_lead(lead, program)?;
            let looked = self.settle_each(lead, &mut record, number, &knows, |record, name| {
                self.look_at(lead, record, number, name, &program.projects)
            })?;
            looked.while_it_runs()
        };
        if let Err(error) = look() {
            end_because_of(program, &error);
        }
    }
}

/// What a lead is told of the `choice` of the person before Nook has looked for it in its lists, if one
/// waits as `has_list` says.
pub(super) fn what_is_said_of(
    choice: &Choice,
    worked: bool,
    has_list: impl FnOnce() -> bool,
) -> Option<&'static str> {
    let says = match choice {
        Choice::Nothing => return None,
        Choice::Numbers(_) if !worked => ADDS,
        Choice::Numbers(_) | Choice::Unclear => NOT_CHOSEN,
    };
    has_list().then_some(says)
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
    let why = ended_because(&describe(error));
    program.stop(&why);
    why
}

/// Says that Nook has ended the program of a lead.
pub(super) fn ended_because(why: &str) -> String {
    format!("Nook ended the program of the lead, because {why}.")
}

#[cfg(test)]
mod tests;
