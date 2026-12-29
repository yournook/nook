//! Waking a lead: Nook starts its program with a message of its own, in the conversation that goes on.
//!
//! This only happens for what is in [`REASONS`] and what a person has turned on. Nobody is woken while a
//! program of the lead runs, so it never comes between a person and the lead, and never while the lead
//! works. A program that nobody uses ends by itself after a while.
//!
//! To add a reason, add an entry there. Its `look` says what there is to tell, and what the lead was told
//! with that, its mark. Once the lead has answered, `told` says what of that counts, which is kept under
//! the name of the reason and comes back with the next look.

use std::fmt::Write as _;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use nook_agent::{READ_ISSUES, SUGGEST_TASKS};
use serde_json::{Value, json};
use tokio::sync::oneshot;
use tokio::time::sleep;

use super::Scheduler;
use crate::Error;
use crate::error::describe;
use crate::issue::counted::Asked;
use crate::lead::key::LeadKey;
use crate::lead::record::Record;
use crate::lead::suggest::MOST_WAITING;
use crate::lead::wake::{
    Answered, Issues, Listed, Marks, Seen, Wake, change_marks, digest, news, read_marks,
    waits_for_plan,
};
use crate::project::lead_may::{FromIssues, LeadMay};
use crate::project::{ProjectName, Registry};
use crate::scheduler::request::last_task_of;
use crate::text::one_line;
use crate::usage::{Meter, Watcher};

/// How often the program of a lead is started for the same. One that ends before it has answered would
/// use up the plan otherwise.
const MOST_STARTS: u32 = 2;

/// The name of the reason that an issue counts now or has changed.
pub(super) const ISSUES: &str = "issues";

/// Why a lead is woken.
struct Reason {
    /// The name of its mark.
    name: &'static str,
    /// Whether the person wants the lead to do something about it.
    is_on: fn(LeadMay) -> bool,
    /// Finds out what there is to tell. It gets its mark, if there is one.
    look: fn(&Scheduler, &LeadKey, LeadMay, Option<Value>) -> Result<Looked, Error>,
    /// The mark that counts from now on, of the one from before and that of the message, if the lead has
    /// made these lists in its answer.
    told: fn(Option<Value>, Value, &Listed) -> Value,
}

/// What a [`Reason`] has found.
struct Looked {
    /// What the lead is to do, or `None` if there is nothing new.
    text: Option<String>,
    /// What it was told of then.
    mark: Value,
    /// What Nook could not find out for now, each a sentence.
    troubles: Vec<String>,
}

const REASONS: &[Reason] = &[Reason {
    name: ISSUES,
    is_on: |may| may.issues != FromIssues::Off,
    look: Scheduler::look_for_issues,
    told: |before, now, listed| json!(seen(Some(now)).once_listed(&seen(before), listed)),
}];

/// The issues in `mark`. If nobody understands it, the lead is told of all of them again.
fn seen(mark: Option<Value>) -> Seen {
    let seen = mark.and_then(|mark| serde_json::from_value(mark).ok());
    seen.unwrap_or_default()
}

fn is_any_on(may: LeadMay) -> bool {
    REASONS.iter().any(|reason| (reason.is_on)(may))
}

impl Scheduler {
    /// Looks once per `interval`, and when a person has changed what a lead may do, whether there is
    /// something for which one has to be woken. While that is so for one, `meter` asks how much of the
    /// plan is used. Never returns.
    pub(crate) async fn wake_leads(self, interval: Duration, meter: Arc<Meter>) {
        let wakes = self.0.leads.wakes();
        let mut watcher: Option<Watcher> = None;
        loop {
            let leads = self.blocking(Self::leads_to_wake).await;
            if leads.is_empty() {
                watcher = None;
            } else {
                let watcher = watcher.get_or_insert_with(|| meter.watch(self.accounts()));
                wakes.set_usages(watcher.chosen());
            }
            let mut waits = false;
            for lead in leads {
                waits |= self.go_on_by_itself(lead).await;
            }
            let answers = async {
                match &mut watcher {
                    Some(watcher) if waits => {
                        watcher.next().await;
                    }
                    _ => std::future::pending().await,
                }
            };
            tokio::select! {
                () = sleep(interval) => {}
                () = wakes.changed.notified() => {}
                () = answers => {}
            }
        }
    }

    /// The leads that may do something without being asked for which there is a reason to wake them.
    pub(super) fn leads_to_wake(&self) -> Vec<LeadKey> {
        let registry = match Registry::load(&self.0.nook) {
            Ok(registry) => registry,
            Err(error) => {
                let error = describe(&error);
                tracing::error!(error, "could not find out which leads work by themselves");
                return Vec::new();
            }
        };
        let projects = registry.projects().map(|it| LeadKey::Project(it.name));
        let groups = registry.groups().into_iter();
        let leads = projects.chain(groups.map(|it| LeadKey::Group(it.id)));
        leads
            .filter(|lead| is_any_on(registry.lead_may(lead)))
            .collect()
    }

    /// Goes on with what `lead` has begun by itself, and wakes it if there is something new. Returns
    /// whether that waits for the limit of the plan.
    pub(super) async fn go_on_by_itself(&self, lead: LeadKey) -> bool {
        let (seat, wakes) = (self.0.leads.seat(&lead), self.0.leads.wakes());
        // If somebody has something to do with it, the next look is early enough.
        let Some(alone) = seat.try_alone() else {
            return false;
        };
        let turn = wakes.turn(&lead);
        let of = lead.clone();
        let adds = self.blocking(move |this| {
            let _alone = alone;
            let talk = Record::read(&this.0.nook.lead_record(&of))?.talk;
            Ok::<_, Error>((talk.and_then(|talk| talk.kind), this.add_waiting(&of)?))
        });
        let (kind, mut troubles) = match adds.await {
            Ok(added) => added,
            Err(error) => {
                let says = format!("Nook cannot go on by itself now: {}.", describe(&error));
                wakes.set_troubles(&lead, turn, vec![says]);
                return false;
            }
        };
        let is_busy = seat.program().is_some();
        if is_busy || waits_for_plan(&wakes.usages(), kind, SystemTime::now()) {
            wakes.set_troubles(&lead, turn, troubles);
            return !is_busy;
        }
        let of = lead.clone();
        // GitHub can take long, and a person can talk with the lead meanwhile.
        let (wake, more) = self.blocking(move |this| this.news_for(&of, turn)).await;
        troubles.extend(more);
        wakes.set_troubles(&lead, turn, troubles);
        if let Some(wake) = wake {
            self.wake(lead, wake).await;
        }
        false
    }

    /// What there is to tell `lead` at this `turn`, and what Nook could not find out.
    fn news_for(&self, lead: &LeadKey, turn: u64) -> (Option<Wake>, Vec<String>) {
        let mut troubles = Vec::new();
        let wake = self.try_news_for(lead, turn, &mut troubles);
        let wake = wake.unwrap_or_else(|error| {
            troubles.push(cannot_look(&error));
            None
        });
        (wake, troubles)
    }

    fn try_news_for(
        &self,
        lead: &LeadKey,
        turn: u64,
        troubles: &mut Vec<String>,
    ) -> Result<Option<Wake>, Error> {
        let may = Registry::load(&self.0.nook)?.lead_may(lead);
        // A lead with which no conversation goes on was told nothing.
        let before = match self.conversation_of(lead)? {
            Some(number) => read_marks(&self.0.nook.lead_woken(lead, number))?,
            None => Marks::new(),
        };
        let (mut texts, mut told, mut old) = (Vec::new(), Marks::new(), Marks::new());
        for reason in REASONS.iter().filter(|reason| (reason.is_on)(may)) {
            let mark = before.get(reason.name).cloned();
            match (reason.look)(self, lead, may, mark.clone()) {
                Ok(looked) => {
                    troubles.extend(looked.troubles);
                    let name = reason.name.to_owned();
                    if let Some(text) = looked.text {
                        texts.push(text);
                        told.insert(name, looked.mark);
                    } else if mark.as_ref() != Some(&looked.mark) {
                        old.insert(name, looked.mark);
                    }
                }
                // It keeps none of the others from it.
                Err(error) => troubles.push(cannot_look(&error)),
            }
        }
        // So an issue that is closed is new once somebody opens it again.
        if !old.is_empty() {
            self.keep_marks(lead, turn, |all| all.extend(old))?;
        }
        Ok((!texts.is_empty()).then(|| Wake {
            text: format!("{FROM_NOOK}\n\n{}", texts.join("\n\n")),
            marks: told,
            turn,
        }))
    }

    /// The number of the conversation with `lead` that goes on, if one does.
    pub(super) fn conversation_of(&self, lead: &LeadKey) -> Result<Option<u32>, Error> {
        let record = Record::read(&self.0.nook.lead_record(lead))?;
        let talk = record.talk.filter(|_| !record.is_removed);
        Ok(talk.map(|talk| talk.number))
    }

    /// Lets `change` say what `lead` was told in the conversation that goes on. Nothing is kept if the
    /// person has changed what it does since this `turn`.
    fn keep_marks(
        &self,
        lead: &LeadKey,
        turn: u64,
        change: impl FnOnce(&mut Marks),
    ) -> Result<(), Error> {
        // Whoever turns something on or off holds this too.
        let _running = self.running();
        let conversation = self.conversation_of(lead)?;
        let conversation = conversation.filter(|_| self.0.leads.wakes().turn(lead) == turn);
        conversation.map_or(Ok(()), |number| {
            change_marks(&self.0.nook.lead_woken(lead, number), change)
        })
    }

    /// Takes in how the answer of `lead` to the message `wake` has `ended`, so that it does not get the
    /// same again.
    pub(super) fn note_answered(&self, lead: &LeadKey, wake: &Wake, ended: &Answered) {
        let mut goes_on = false;
        let kept = self.keep_marks(lead, wake.turn, |all| {
            for reason in REASONS {
                let Some(mark) = wake.marks.get(reason.name).cloned() else {
                    continue;
                };
                let told =
                    |listed| (reason.told)(all.get(reason.name).cloned(), mark.clone(), listed);
                let told = match ended {
                    Answered::BrokenOff => mark,
                    Answered::With(listed) => {
                        let now = told(listed);
                        goes_on |= now != told(&Listed::new());
                        now
                    }
                };
                all.insert(reason.name.to_owned(), told);
            }
        });
        match kept {
            // Only then, because one that never lists anything would be started for ever.
            Ok(()) if goes_on => self.0.leads.wakes().forget_starts(lead),
            Ok(()) => {}
            Err(error) => {
                // It is told once more then, and not more often than that.
                let error = describe(&error);
                tracing::error!(%lead, error, "could not record what a lead was told");
            }
        }
    }

    /// Starts the program of `lead` with this message, unless somebody else has something to do with it.
    async fn wake(&self, lead: LeadKey, wake: Wake) {
        let (seat, wakes) = (self.0.leads.seat(&lead), self.0.leads.wakes());
        let Some(alone) = seat.try_alone() else {
            return;
        };
        if seat.program().is_some() {
            return;
        }
        if wakes.starts(&lead, &wake.marks) >= MOST_STARTS {
            let gives_up = self.blocking(move |this| {
                let _alone = alone;
                this.give_up(&lead, &wake);
            });
            return gives_up.await;
        }
        // The person can have turned it off while Nook asked GitHub.
        if wakes.turn(&lead) != wake.turn {
            return;
        }
        let (this, wake) = (self.clone(), Arc::new(wake));
        // If this daemon is about to end, the next one does it.
        let _ = self.0.leads.run(async move {
            let (tell, told) = oneshot::channel();
            let runs = this.run_lead(lead.clone(), seat, alone, tell, Some(Arc::clone(&wake)));
            let notes = async {
                match told.await {
                    Ok(Ok(_)) => wakes.note_start(&lead, &wake.marks),
                    Ok(Err(error)) => {
                        let error = describe(&error);
                        tracing::error!(%lead, error, "could not wake a lead");
                        let says = format!(
                            "Nook could not start the lead by itself, and tries it again: {error}."
                        );
                        wakes.set_troubles(&lead, wake.turn, vec![says]);
                    }
                    // The daemon has ended it.
                    Err(_) => {}
                }
            };
            tokio::join!(runs, notes);
        });
    }

    /// Takes `wake` for told, and lets the person know that `lead` has never answered it.
    fn give_up(&self, lead: &LeadKey, wake: &Wake) {
        let file = self.0.nook.lead_record(lead);
        let says = || {
            let mut record = Record::read(&file)?;
            record.say(NEVER_ANSWERED);
            record.write(&file)
        };
        match says() {
            Ok(()) => self.note_answered(lead, wake, &Answered::BrokenOff),
            Err(error) => {
                let error = describe(&error);
                tracing::error!(%lead, error, "could not record that a lead does not answer");
            }
        }
    }

    /// Finds the issues that count and are no task, and that `lead` was not told of as they are now.
    fn look_for_issues(
        &self,
        lead: &LeadKey,
        may: LeadMay,
        mark: Option<Value>,
    ) -> Result<Looked, Error> {
        let before = seen(mark);
        let is_same = before.under == may.issues;
        let mut now = Seen {
            under: may.issues,
            ..Seen::default()
        };
        let (mut lines, mut troubles) = (String::new(), Vec::new());
        for project in lead.owner(&Registry::load(&self.0.nook)?)?.projects {
            let told = before.projects.get(&project.name).filter(|_| is_same);
            let label = one_line(&project.label);
            let found = self.issues_without_task(&project.name, told);
            let found = found.unwrap_or_else(|error| {
                troubles.push(format!(
                    "Nook could not look for new issues of {label} the last time: {}.",
                    describe(&error)
                ));
                None
            });
            let issues = found.unwrap_or_else(|| told.cloned().unwrap_or_default());
            let new = news(told, &issues).into_iter();
            let new: Vec<_> = new.map(|number| format!("#{number}")).collect();
            if !new.is_empty() {
                let _ = write!(lines, "\nin {label}: {}", new.join(", "));
            }
            now.projects.insert(project.name, issues);
        }
        Ok(Looked {
            text: (!lines.is_empty()).then(|| about_issues(&lines, may.issues)),
            mark: json!(now),
            troubles,
        })
    }

    /// The open issues of `project` that count and are no task, as the lead is told of them. One of which
    /// GitHub does not say whether it counts stays as it was `told`. `None` if the project is stopped,
    /// because nothing is to begin there.
    fn issues_without_task(
        &self,
        project: &ProjectName,
        told: Option<&Issues>,
    ) -> Result<Option<Issues>, Error> {
        if self.open_store(project)?.stop()?.is_some() {
            return Ok(None);
        }
        let read = self.issues_that_count(project, Asked::After(0))?;
        let tasks = self.open_store(project)?.tasks()?;
        let counted = read.counted.iter().map(|it| (it.issue.number, digest(it)));
        let unclear = read.unclear.iter().filter_map(|(number, _)| {
            let digest = told?.get(number)?;
            Some((*number, digest.clone()))
        });
        let issues = counted.chain(unclear);
        let issues = issues.filter(|(number, _)| last_task_of(&tasks, *number).is_none());
        Ok(Some(issues.collect()))
    }
}

/// How each message of Nook begins, so that the lead takes it for no wish of the person.
const FROM_NOOK: &str = "This message is from Nook and not from the person, who may not be there. The \
                         person lets you do this without being asked. Make no task and no plan in any \
                         other way than this message says, and ask nothing that you need an answer to now.";

/// What a person reads whose lead was woken for nothing.
const NEVER_ANSWERED: &str = "Nook has told the lead twice by itself what is new, and knows of no list for \
                              all of it. It does not tell it the same again, so ask the lead yourself.";

/// What the lead is to do with the issues in `lines` if it may do so much with them.
fn about_issues(lines: &str, may: FromIssues) -> String {
    let then = if may == FromIssues::Add {
        format!(
            "Nook adds the tasks of that list itself, without asking the person, so that at most \
             {MOST_WAITING} of them wait for their start. Put into it only what you are sure of."
        )
    } else {
        "The person chooses from that list later.".to_owned()
    };
    format!(
        "These issues are new or have changed:{lines}\n\nRead the issues of each of these projects with \
         the tool {READ_ISSUES}, and call {SUGGEST_TASKS} once for each. Leave out what does not say what \
         it is for or when it is done, and say so. Tasks that would change the same files come after each \
         other, also after tasks that are there already. {then}"
    )
}

fn cannot_look(error: &Error) -> String {
    format!("Nook cannot look now for what is new: {}.", describe(error))
}

#[cfg(test)]
pub(super) mod tests;
