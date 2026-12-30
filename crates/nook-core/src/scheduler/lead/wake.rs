//! Waking a lead: Nook starts its program with a message of its own, in the conversation that goes on.
//!
//! This only happens for what is in [`REASONS`] and what a person has turned on. Nobody is woken while a
//! program of the lead runs, so it never comes between a person and the lead, and never while the lead
//! works. A program that nobody uses ends by itself after a while.
//!
//! To add a reason, add an entry there. Its `look` says what there is to tell, and what the lead is told
//! with that, its mark. Whatever makes that done keeps it under the name of the reason, as
//! [`Scheduler::note_listed`] does for issues, and it comes back with the next look. If nothing comes of
//! it, or somebody breaks the answer off, Nook keeps all of it.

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
use crate::lead::plan;
use crate::lead::record::Record;
use crate::lead::seen::{Issues, Seen, digest, news};
use crate::lead::suggest::{MOST_WAITING, Suggestion};
use crate::lead::wake::{Doing, Marks, Wake, change_marks, read_marks, waits_for_plan};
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

/// The name of the reason that a task has stopped and needs somebody. Its mark has only those with which
/// the lead did nothing although it was woken for them twice.
pub(super) const STOPPED: &str = "stopped";

/// Why a lead is woken.
struct Reason {
    /// The name of its mark.
    name: &'static str,
    /// Whether the person wants the lead to do something about it.
    is_on: fn(LeadMay) -> bool,
    /// Finds out what there is to tell. It gets its mark, if there is one.
    look: Look,
    /// The mark that has both what the lead was told before and what it is told now.
    both: fn(Option<Value>, Value) -> Value,
}

/// The number of the conversation that goes on, if one does.
type InTalk = Option<u32>;

type Look = fn(&Scheduler, &LeadKey, LeadMay, InTalk, Option<Value>) -> Result<Looked, Error>;

/// What a [`Reason`] has found.
pub(super) struct Looked {
    /// What the lead is to do, and what it is told with that. `None` if there is nothing new.
    pub(super) news: Option<(String, Value)>,
    /// What of the mark from before still holds.
    pub(super) left: Value,
    /// What Nook could not find out for now, each a sentence.
    pub(super) troubles: Vec<String>,
}

const REASONS: &[Reason] = &[
    Reason {
        name: ISSUES,
        is_on: |may| may.issues != FromIssues::Off,
        look: Scheduler::look_for_issues,
        both,
    },
    Reason {
        name: STOPPED,
        is_on: |may| may.small_things,
        look: Scheduler::look_for_stopped,
        both,
    },
];

fn both(before: Option<Value>, now: Value) -> Value {
    json!(Seen::of(before).and(Seen::of(Some(now))))
}

pub(super) fn is_any_on(may: LeadMay) -> bool {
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
        let kind = match adds.await {
            Ok((kind, troubles)) => {
                wakes.set_troubles(&lead, turn, Doing::Adding, troubles);
                kind
            }
            Err(error) => {
                let says = format!("Nook cannot go on by itself now: {}.", describe(&error));
                wakes.set_troubles(&lead, turn, Doing::Adding, vec![says]);
                return false;
            }
        };
        let is_busy = seat.program().is_some();
        if is_busy || waits_for_plan(&wakes.usages(), kind, SystemTime::now()) {
            return !is_busy;
        }
        let of = lead.clone();
        // GitHub can take long, and a person can talk with the lead meanwhile.
        let (wake, troubles) = self.blocking(move |this| this.news_for(&of, turn)).await;
        wakes.set_troubles(&lead, turn, Doing::Waking, troubles.clone());
        if let Some(wake) = wake {
            self.wake(lead, wake, troubles).await;
        } else if troubles.is_empty() {
            // Whatever it was started for is over, so what comes next is told for the first time.
            wakes.forget_starts(&lead);
        }
        false
    }

    /// What there is to tell `lead` at this `turn`, and what Nook could not find out.
    pub(super) fn news_for(&self, lead: &LeadKey, turn: u64) -> (Option<Wake>, Vec<String>) {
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
        let (conversation, before) = self.marks_of(lead)?;
        let (mut texts, mut told, mut left) = (Vec::new(), Marks::new(), before.clone());
        for reason in REASONS.iter().filter(|reason| (reason.is_on)(may)) {
            let (name, mark) = (reason.name.to_owned(), before.get(reason.name).cloned());
            match (reason.look)(self, lead, may, conversation, mark) {
                Ok(looked) => {
                    troubles.extend(looked.troubles);
                    left.insert(name.clone(), looked.left);
                    if let Some((text, mark)) = looked.news {
                        texts.push(text);
                        told.insert(name, mark);
                    }
                }
                // It keeps none of the others from it.
                Err(error) => troubles.push(cannot_look(&error)),
            }
        }
        // So an issue that is closed is new once somebody opens it again.
        if let Some(number) = conversation.filter(|_| left != before) {
            // What the lead was told while GitHub was asked stays, and the next look finds the rest.
            let is_same = |all: &mut Marks| {
                if *all == before {
                    all.clone_from(&left);
                }
            };
            self.keep_marks(lead, turn, number, is_same)?;
        }
        Ok((!texts.is_empty()).then(|| Wake {
            text: format!("{FROM_NOOK}\n\n{}", texts.join("\n\n")),
            marks: told,
            turn,
            before: (conversation, conversation.map_or_default(|_| left)),
        }))
    }

    /// The number of the conversation with `lead` that goes on, and what the lead was told in it. A lead
    /// with which none goes on was told nothing.
    fn marks_of(&self, lead: &LeadKey) -> Result<(InTalk, Marks), Error> {
        let conversation = self.conversation_of(lead)?;
        let marks = match conversation {
            Some(number) => read_marks(&self.0.nook.lead_woken(lead, number))?,
            None => Marks::new(),
        };
        Ok((conversation, marks))
    }

    /// The number of the conversation with `lead` that goes on, if one does.
    pub(super) fn conversation_of(&self, lead: &LeadKey) -> Result<Option<u32>, Error> {
        let record = Record::read(&self.0.nook.lead_record(lead))?;
        let talk = record.talk.filter(|_| !record.is_removed);
        Ok(talk.map(|talk| talk.number))
    }

    /// Lets `change` say what `lead` was told in the `conversation` with this number. Nothing is kept if
    /// another one goes on by now, or if the person has changed what the lead does since this `turn`.
    fn keep_marks(
        &self,
        lead: &LeadKey,
        turn: u64,
        conversation: u32,
        change: impl FnOnce(&mut Marks),
    ) -> Result<(), Error> {
        // Whoever turns something on or off holds this too.
        let _running = self.running();
        let goes_on = self.conversation_of(lead)? == Some(conversation);
        if !goes_on || self.0.leads.wakes().turn(lead) != turn {
            return Ok(());
        }
        change_marks(&self.0.nook.lead_woken(lead, conversation), change)
    }

    /// Takes everything in the message `wake` for told in this `conversation` of `lead`. If it has made a
    /// list for one of the projects in `listed`, what the list says of an issue counts: one can have had
    /// no room, or its task was refused.
    pub(super) fn note_all_told(
        &self,
        lead: &LeadKey,
        conversation: u32,
        wake: &Wake,
        listed: &[ProjectName],
    ) {
        let file = self.0.nook.lead_suggestions(lead, conversation);
        let lists: Vec<Suggestion> = if listed.is_empty() {
            Vec::new()
        } else {
            plan::read(&file).unwrap_or_default()
        };
        let mut marks = wake.marks.clone();
        if let Some(mark) = marks.remove(ISSUES) {
            let mut told = Seen::of(Some(mark));
            for project in listed {
                if let Some(list) = lists.iter().rfind(|it| it.project == *project) {
                    let tasks = list.tasks.iter().map(|it| it.read.number);
                    let left = list.left_out.iter().map(|it| it.issue);
                    told.forget(project, &tasks.chain(left).collect::<Vec<_>>());
                }
            }
            marks.insert(ISSUES.to_owned(), json!(told));
        }
        let kept = self.keep_marks(lead, wake.turn, conversation, |all| {
            for reason in REASONS {
                if let Some(mark) = marks.get(reason.name).cloned() {
                    let both = (reason.both)(all.remove(reason.name), mark);
                    all.insert(reason.name.to_owned(), both);
                }
            }
        });
        self.has_noted(lead, kept.map(|()| true));
    }

    /// Takes in that `lead` has made a list in this `conversation` with these `issues` of `project`, as it
    /// has read them. It is told of none of them again, whoever wanted the list. Only a list with something
    /// that it had not judged yet shows that it goes on. Otherwise one issue that it never names, such as
    /// one that is too long to be given to it, would wake it for ever.
    pub(super) fn note_listed(
        &self,
        lead: &LeadKey,
        conversation: u32,
        project: ProjectName,
        issues: Issues,
    ) {
        let keep = || {
            let _running = self.running();
            let under = Registry::load(&self.0.nook)?.lead_may(lead).issues;
            if under == FromIssues::Off {
                // Whoever turns it on wants it to begin anew.
                return Ok(false);
            }
            let mut goes_on = false;
            let now = Seen {
                under,
                projects: [(project, issues)].into(),
            };
            change_marks(&self.0.nook.lead_woken(lead, conversation), |all| {
                let before = Seen::of(all.remove(ISSUES));
                let both = before.clone().and(now);
                goes_on = both != before;
                all.insert(ISSUES.to_owned(), json!(both));
            })?;
            Ok(goes_on)
        };
        self.has_noted(lead, keep());
    }

    /// Forgets that `lead` was told of these `issues` of `project` in this `conversation`.
    pub(super) fn note_untold(
        &self,
        lead: &LeadKey,
        conversation: u32,
        project: &ProjectName,
        issues: &[u64],
    ) -> Result<(), Error> {
        let _running = self.running();
        change_marks(&self.0.nook.lead_woken(lead, conversation), |all| {
            let mut told = Seen::of(all.remove(ISSUES));
            told.forget(project, issues);
            all.insert(ISSUES.to_owned(), json!(told));
        })
    }

    /// Goes on after what `lead` was told is `kept`, which says whether something of it is new.
    fn has_noted(&self, lead: &LeadKey, kept: Result<bool, Error>) {
        match kept {
            Ok(true) => self.0.leads.wakes().forget_starts(lead),
            Ok(false) => {}
            Err(error) => {
                // It is told once more then, and not more often than that.
                let error = describe(&error);
                tracing::error!(%lead, error, "could not record what a lead was told");
            }
        }
    }

    /// Starts the program of `lead` with this message, unless somebody else has something to do with it.
    /// If it does not start, the person reads that after the `troubles` that Nook had to find out all of
    /// it.
    pub(super) async fn wake(&self, lead: LeadKey, wake: Wake, mut troubles: Vec<String>) {
        let (seat, wakes) = (self.0.leads.seat(&lead), self.0.leads.wakes());
        let Some(alone) = seat.try_alone() else {
            return;
        };
        if seat.program().is_some() {
            return;
        }
        let gives_up = wakes.starts(&lead) >= MOST_STARTS;
        let (of, wake) = (lead.clone(), Arc::new(wake));
        let news = Arc::clone(&wake);
        let goes_on = self.blocking(move |this| {
            // The person can have turned it off, cleared the conversation, or had a list made while Nook
            // asked GitHub. If nobody can tell, the next look says so.
            let may = Registry::load(&this.0.nook).map(|registry| registry.lead_may(&of));
            let is_on = |it: &&Reason| may.as_ref().is_ok_and(|may| (it.is_on)(*may));
            let still_on = REASONS.iter().filter(is_on);
            let is_same = still_on
                .filter(|it| news.marks.contains_key(it.name))
                .count()
                == news.marks.len()
                && this.0.leads.wakes().turn(&of) == news.turn
                && this.marks_of(&of).is_ok_and(|now| now == news.before);
            if is_same && gives_up {
                this.give_up(&of, &news);
            }
            (is_same && !gives_up).then_some(alone)
        });
        let Some(alone) = goes_on.await else {
            return;
        };
        let this = self.clone();
        // If this daemon is about to end, the next one does it.
        let _ = self.0.leads.run(async move {
            let (tell, told) = oneshot::channel();
            let runs = this.run_lead(lead.clone(), seat, alone, tell, Some(Arc::clone(&wake)));
            let notes = async {
                match told.await {
                    Ok(Ok(_)) => wakes.note_start(&lead),
                    Ok(Err(error)) => {
                        let error = describe(&error);
                        tracing::error!(%lead, error, "could not wake a lead");
                        troubles.push(format!(
                            "Nook could not start the lead by itself, and tries it again: {error}."
                        ));
                        wakes.set_troubles(&lead, wake.turn, Doing::Waking, troubles);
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
        let Some(conversation) = wake.before.0 else {
            // Those starts were for one that is over.
            return self.0.leads.wakes().forget_starts(lead);
        };
        let file = self.0.nook.lead_record(lead);
        let says = || {
            let mut record = Record::read(&file)?;
            record.say(NEVER_ANSWERED);
            record.write(&file)
        };
        match says() {
            Ok(()) => self.note_all_told(lead, conversation, wake, &[]),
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
        conversation: InTalk,
        mark: Option<Value>,
    ) -> Result<Looked, Error> {
        let before = Seen::of(mark);
        let is_same = before.under == may.issues;
        let [mut now, mut news_of] = [(); 2].map(|()| Seen {
            under: may.issues,
            ..Seen::default()
        });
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
            let mut new = news(told, &issues);
            if let Some(number) = conversation.filter(|_| !new.is_empty()) {
                let later = self.without_room(lead, number, &project.name, may.issues, &issues)?;
                new.retain(|number| !later.contains(number));
            }
            if !new.is_empty() {
                let names: Vec<_> = new.iter().map(|number| format!("#{number}")).collect();
                let _ = write!(lines, "\nin {label}: {}", names.join(", "));
                let new = new.into_iter();
                let new = new.map(|number| (number, issues[&number].clone()));
                news_of.projects.insert(project.name.clone(), new.collect());
            }
            now.projects.insert(project.name, issues);
        }
        let text = (!lines.is_empty()).then(|| about_issues(&lines, may.issues));
        Ok(Looked {
            news: text.map(|text| (text, json!(news_of))),
            left: json!(before.left_in(&now)),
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
pub(super) const NEVER_ANSWERED: &str = "Nook has told the lead twice by itself what is new, and it has not dealt with \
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
         it is for or when it is done, and say so. If more of them can begin than a list has room for, \
         leave out the others with `no_room`, and Nook tells you of them again later. Tasks that would change the same files come after each \
         other, also after tasks that are there already. {then}"
    )
}

fn cannot_look(error: &Error) -> String {
    format!("Nook cannot look now for what is new: {}.", describe(error))
}

#[cfg(test)]
pub(super) mod tests;
