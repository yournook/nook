//! What a lead may do without being asked, and the tasks that Nook adds from its lists because of that,
//! see [`crate::project::lead_may`].
//!
//! A list says which of its tasks are still to be added, and it is written before the first of them is.
//! So a daemon that is killed at any point leaves what the next one goes on with, and an issue that is a
//! task by then gets no other one.

use std::time::SystemTime;

use super::issues::{Made, Room};
use super::wake::ISSUES;
use super::{Scheduler, describe};
use crate::Error;
use crate::config::load_project;
use crate::event::ByLead;
use crate::lead::key::{LeadKey, Owner};
use crate::lead::plan;
use crate::lead::protocol::{LeadTask, LeftIssue};
use crate::lead::record::Record;
use crate::lead::suggest::{self, MOST_WAITING, Suggestion};
use crate::lead::wake::{change_marks, waits_for_plan};
use crate::project::lead_may::{self, FromIssues, LeadMay};
use crate::project::{ProjectName, Registry};
use crate::scheduler::request::last_task_of;
use crate::task::Task;
use crate::text::one_line;

impl Scheduler {
    /// Changes what `lead` may do without being asked, and leaves what is `None`. Returns what it may do
    /// now. Once this has turned something off, nothing is done because of it anymore.
    ///
    /// # Errors
    ///
    /// Fails if there is no such project or group, and if the registry cannot be read or written.
    pub(crate) async fn let_lead(
        &self,
        lead: LeadKey,
        issues: Option<FromIssues>,
        small_things: Option<bool>,
    ) -> Result<LeadMay, Error> {
        self.find_registered(&lead).await?;
        // To turn it off waits for nobody. To turn it on waits for whoever still works with a list, because
        // it begins anew.
        let alone = match issues {
            None | Some(FromIssues::Off) => None,
            Some(_) => Some(self.0.leads.seat(&lead).alone().await),
        };
        self.blocking(move |this| {
            let _alone = alone;
            let (nook, wakes) = (&this.0.nook, this.0.leads.wakes());
            // Tasks are added, and marks are kept, only while this is held.
            let _running = this.running();
            let before = Registry::load(nook)?.lead_may(&lead);
            let issues = issues.unwrap_or(before.issues);
            if issues != before.issues && issues != FromIssues::Off {
                this.begin_anew(&lead)?;
            }
            let (before, now) = lead_may::change(nook, &lead, |may| {
                may.issues = issues;
                may.small_things = small_things.unwrap_or(may.small_things);
            })?;
            if before.issues != now.issues {
                wakes.turned(&lead);
            }
            if before != now {
                wakes.changed.notify_one();
            }
            Ok(now)
        })
        .await
    }

    /// Forgets which issues `lead` was told of and which tasks it still had to add. So whoever turns that
    /// on again hears of all of them, and a list from before is only one to choose from.
    fn begin_anew(&self, lead: &LeadKey) -> Result<(), Error> {
        let Some(conversation) = self.conversation_of(lead)? else {
            return Ok(());
        };
        let file = self.0.nook.lead_suggestions(lead, conversation);
        let mut lists: Vec<Suggestion> = plan::read(&file)?;
        if lists.iter().any(|it| !it.to_add.is_empty()) {
            for list in &mut lists {
                list.to_add.clear();
            }
            plan::write(&file, &lists)?;
        }
        change_marks(&self.0.nook.lead_woken(lead, conversation), |marks| {
            marks.remove(ISSUES);
        })
    }

    /// Adds what `lead` still has to add by itself, as far as there is room and the plan allows it. What
    /// the person does not want anymore is dropped. The caller holds the
    /// [`Seat::alone`](crate::lead::seat::Seat::alone). Returns what kept Nook from it for now, each a
    /// sentence.
    ///
    /// # Errors
    ///
    /// Fails if what is known of the lead cannot be read or written. All of it is tried again then.
    pub(super) fn add_waiting(&self, lead: &LeadKey) -> Result<Vec<String>, Error> {
        let file = self.0.nook.lead_record(lead);
        let mut record = Record::read(&file)?;
        let talk = record.talk.as_ref().filter(|_| !record.is_removed);
        let Some(conversation) = talk.map(|talk| talk.number) else {
            return Ok(Vec::new());
        };
        let lists_file = self.0.nook.lead_suggestions(lead, conversation);
        let mut lists: Vec<Suggestion> = plan::read(&lists_file)?;
        if lists.iter().all(|it| it.to_add.is_empty()) {
            return Ok(Vec::new());
        }
        let last = suggest::current(&lists).into_iter();
        let last: Vec<_> = last.map(|it| it.call.clone()).collect();
        let owner = lead.owner(&Registry::load(&self.0.nook)?)?;
        let (mut said, mut troubles) = (Vec::new(), Vec::new());
        for list in lists.iter_mut().filter(|it| !it.to_add.is_empty()) {
            let is_wanted = last.contains(&list.call) && owner.has(&list.project);
            if is_wanted && self.adds_by_itself(lead)? {
                // One project that cannot be read keeps the lead from no other.
                let trouble = self.add_of(lead, &owner, conversation, list, &mut said);
                troubles.extend(trouble.unwrap_or_else(|error| Some(cannot_add(list, &error))));
            } else {
                list.to_add.clear();
            }
        }
        // Before the lists, so that a daemon that is killed in between says it once more and not never.
        if !said.is_empty() {
            for sentence in said {
                record.say(sentence);
            }
            record.write(&file)?;
        }
        plan::write(&lists_file, &lists)?;
        Ok(troubles)
    }

    /// Whether `lead` adds the tasks of its lists itself.
    pub(super) fn adds_by_itself(&self, lead: &LeadKey) -> Result<bool, Error> {
        let registry = Registry::load(&self.0.nook)?;
        Ok(registry.lead_may(lead).issues == FromIssues::Add)
    }

    /// Adds what can be added of one `list`. What became of its tasks goes into `said`.
    fn add_of(
        &self,
        lead: &LeadKey,
        owner: &Owner,
        conversation: u32,
        list: &mut Suggestion,
        said: &mut Vec<String>,
    ) -> Result<Option<String>, Error> {
        let made = self.make_waiting(lead, owner, conversation, list);
        if made.is_err() && !self.adds_by_itself(lead)? {
            // Somebody has turned it off meanwhile.
            list.to_add.clear();
            return Ok(None);
        }
        let tasks = self.open_store(&list.project)?.tasks()?;
        let mut trouble = None;
        let made = made.unwrap_or_else(|error| {
            trouble = Some(cannot_add(list, &error));
            Made::default()
        });
        let label = owner.projects.iter().find(|it| it.name == list.project);
        let label = label.map_or(list.project.as_str(), |it| &it.label);
        let mut is_over = Vec::new();
        for it in list.waiting() {
            let issue = it.read.number;
            if let Some(task) = last_task_of(&tasks, issue) {
                is_over.push(it.number);
                said.extend(match task.by_lead.as_deref() {
                    Some(by) if by.by_itself && by.lead == *lead => Some(format!(
                        "{} · from #{issue} · {}",
                        LeadTask::new(&list.project, label, task).line(),
                        one_line(&it.task.reason)
                    )),
                    // The person has chosen it, and has heard of that.
                    Some(by) if by.lead == *lead => None,
                    _ => Some(format!("left out #{issue}: it is task {} already", task.id)),
                });
            } else if let Some(why) = made.refused.get(&issue) {
                is_over.push(it.number);
                said.push(format!("left out #{issue}: {why}"));
            } else if let Some(why) = made.unclear.get(&issue) {
                trouble = Some(format!(
                    "Nook cannot add a task from #{issue} now, and tries it again: {why}."
                ));
            }
        }
        list.to_add.retain(|number| !is_over.contains(number));
        let is_made = |issue| last_task_of(&tasks, issue).is_some();
        if list.tasks.iter().all(|it| is_made(it.read.number)) {
            // Nobody is shown the list itself anymore.
            said.extend(list.left_out.iter().map(LeftIssue::line));
        }
        Ok(trouble)
    }

    fn make_waiting(
        &self,
        lead: &LeadKey,
        owner: &Owner,
        conversation: u32,
        list: &Suggestion,
    ) -> Result<Made, Error> {
        let mut waiting = 0;
        // Also in a project that has left the group since.
        for project in Registry::load(&self.0.nook)?.projects() {
            let tasks = self.open_store(&project.name).and_then(|it| it.tasks());
            match tasks {
                Ok(tasks) => waiting += waiting_of(lead, &tasks),
                // Nobody knows how many wait there.
                Err(error) if owner.has(&project.name) => return Err(error),
                Err(error) => {
                    let (project, error) = (&project.name, describe(&error));
                    tracing::warn!(%project, error, "could not count the tasks of a lead");
                }
            }
        }
        let room = MOST_WAITING.saturating_sub(waiting);
        if room == 0 || self.is_near_limit(&list.project)? {
            return Ok(Made::default());
        }
        let chosen: Vec<_> = list.waiting().collect();
        self.make(lead, conversation, list, &chosen, Room::For(room))
    }

    /// Whether the agent of a new task of `project` would work near the limit of its plan.
    fn is_near_limit(&self, project: &ProjectName) -> Result<bool, Error> {
        let (_, loaded) = load_project(&self.0.nook, project)?;
        let kind = loaded.config.agent(None)?.kind;
        let usages = self.0.leads.wakes().usages();
        // One without a kind has no plan that Nook knows of.
        Ok(kind.is_some_and(|kind| waits_for_plan(&usages, Some(kind), SystemTime::now())))
    }
}

/// What a person reads if `error` kept Nook from adding what waits of `list`.
fn cannot_add(list: &Suggestion, error: &Error) -> String {
    let issues = list.waiting().map(|it| format!("#{}", it.read.number));
    let issues: Vec<_> = issues.collect();
    format!(
        "Nook could not add the tasks from {} by itself, and tries it again: {}.",
        issues.join(", "),
        describe(error)
    )
}

/// How many of the `tasks` were added by `lead` without being asked and have not started yet.
fn waiting_of<'a>(lead: &LeadKey, tasks: impl IntoIterator<Item = &'a Task>) -> usize {
    let is_by = |by: &ByLead| by.by_itself && by.lead == *lead;
    let tasks = tasks.into_iter().filter(|task| task.never_ran());
    let of_it = tasks.filter(|task| task.by_lead.as_deref().is_some_and(is_by));
    of_it.count()
}

/// Fails if the lead `by` may not add so many `more` tasks to those of the project that are `there`
/// without being asked. The caller holds what keeps both as they are until the tasks are recorded.
pub(in crate::scheduler) fn ensure_may_add<'a>(
    registry: &Registry,
    by_lead: Option<&ByLead>,
    there: impl IntoIterator<Item = &'a Task>,
    more: usize,
) -> Result<(), Error> {
    let Some(by) = by_lead.filter(|by| by.by_itself) else {
        return Ok(());
    };
    if registry.lead_may(&by.lead).issues != FromIssues::Add {
        return Err(Error::other(
            "the lead may not add tasks by itself anymore, because the person has turned that off",
        ));
    }
    if waiting_of(&by.lead, there) + more > MOST_WAITING {
        return Err(Error::other(format!(
            "at most {MOST_WAITING} tasks that the lead has added by itself wait for their start"
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests;
