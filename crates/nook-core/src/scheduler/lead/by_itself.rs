//! What a lead may do without being asked, and the tasks that Nook adds from its lists because of that,
//! see [`crate::project::lead_may`].
//!
//! A list says which of its tasks are still to be added, and it is written before the first of them is.
//! So a daemon that is killed at any point leaves what the next one goes on with, and an issue that is a
//! task by then gets no other one.

use std::collections::BTreeSet;
use std::time::SystemTime;

use super::issues::{Made, Room};
use super::wake::{ISSUES, STOPPED, is_any_on};
use super::{Scheduler, describe};
use crate::Error;
use crate::config::load_project;
use crate::event::ByLead;
use crate::lead::key::{LeadKey, Owner};
use crate::lead::protocol::LeadTask;
use crate::lead::record::Record;
use crate::lead::seen::Issues;
use crate::lead::suggest::{self, MOST_WAITING, Suggestion};
use crate::lead::wake::{change_marks, waits_for_plan};
use crate::lead::{did, plan};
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
            if before.issues != now.issues || !is_any_on(now) {
                wakes.turned(&lead);
            }
            if !before.small_things && now.small_things {
                this.forget_mark(&lead, STOPPED)?;
                wakes.forget_starts(&lead);
            }
            // The look that this wakes passes over a lead that somebody has for themselves.
            drop(alone);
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
        if lists
            .iter()
            .any(|it| !it.to_add.is_empty() || !it.for_person.is_empty())
        {
            for list in &mut lists {
                list.to_add.clear();
                list.for_person.clear();
            }
            plan::write(&file, &lists)?;
        }
        self.forget_mark(lead, ISSUES)
    }

    /// Forgets what `lead` was told for the reason with this `name` in the conversation that goes on.
    fn forget_mark(&self, lead: &LeadKey, name: &str) -> Result<(), Error> {
        let Some(conversation) = self.conversation_of(lead)? else {
            return Ok(());
        };
        change_marks(&self.0.nook.lead_woken(lead, conversation), |marks| {
            marks.remove(name);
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
        let owner = lead.owner(&Registry::load(&self.0.nook)?)?;
        let (mut has_done, mut troubles, mut untold) = (false, Vec::new(), Vec::new());
        // What a later list does not name is still to be added from the one that promised it.
        for list in lists.iter_mut().filter(|it| !it.to_add.is_empty()) {
            if owner.has(&list.project) && self.adds_by_itself(lead)? {
                // One project that cannot be read keeps the lead from no other.
                let mut did = Did::default();
                let trouble = self.add_of(lead, &owner, conversation, list, &mut did);
                troubles.extend(trouble.unwrap_or_else(|error| Some(cannot_add(list, &error))));
                // Nobody has made that task, so the lead hears of the issue again. It does so once, or
                // the two could go on like that for ever.
                let again = did.refused.iter().copied();
                let again =
                    again.filter(|issue| !record.was_refused(conversation, &list.call, *issue));
                untold.push((list.project.clone(), again.collect::<Vec<_>>()));
                has_done |= !did.texts.is_empty();
                for (issue, text) in did.texts {
                    let from = (list.call.as_str(), issue);
                    let done = did::Did::new(SystemTime::now(), conversation, from, text);
                    record.keep_did(done.refused(did.refused.contains(&issue)));
                }
            } else {
                list.to_add.clear();
            }
        }
        // Before the lists, so that a daemon that is killed in between finds all of it there again.
        if has_done {
            if let Some(program) = self.0.leads.seat(lead).program() {
                program.has_done_something();
            } else if let Some(talk) = &mut record.talk {
                talk.is_answered = true;
            }
            record.write(&file)?;
        }
        for (project, issues) in untold.iter().filter(|(_, issues)| !issues.is_empty()) {
            self.note_untold(lead, conversation, project, issues)?;
        }
        plan::write(&lists_file, &lists)?;
        if has_done {
            self.0.leads.tell();
        }
        Ok(troubles)
    }

    /// The issues of `project` that the last list of `lead` in this `conversation` left out only for lack
    /// of room, as long as there is still none for them. These `issues` are open and no task.
    pub(super) fn without_room(
        &self,
        lead: &LeadKey,
        conversation: u32,
        project: &ProjectName,
        may: FromIssues,
        issues: &Issues,
    ) -> Result<BTreeSet<u64>, Error> {
        let lists: Vec<Suggestion> = plan::read(&self.0.nook.lead_suggestions(lead, conversation))?;
        let of_it = lists.iter().filter(|it| it.project == *project);
        let Some(last) = of_it.clone().next_back() else {
            return Ok(BTreeSet::new());
        };
        let left = last.left_out.iter().filter(|it| it.no_room);
        let left: BTreeSet<_> = left.map(|it| it.issue).collect();
        if left.is_empty() {
            return Ok(left);
        }
        let has_room = if may == FromIssues::Add && last.for_person.is_empty() {
            of_it.clone().all(|it| it.to_add.is_empty())
                && self.count_waiting(lead, |name| name == project)? < MOST_WAITING
        } else {
            // A new list takes the place of this one, so the person first has to have chosen from it.
            let mut listed = last.tasks.iter();
            listed.any(|it| !issues.contains_key(&it.read.number))
        };
        Ok(if has_room { BTreeSet::new() } else { left })
    }

    /// What Nook still adds by itself from lists of `lead` that a later one has taken the place of, a
    /// sentence. Whoever shows the last lists says if they cannot be read.
    pub(super) fn still_adds(&self, lead: &LeadKey, conversation: u32) -> Option<String> {
        if !self.adds_by_itself(lead).ok()? {
            return None;
        }
        let lists: Vec<Suggestion> =
            plan::read(&self.0.nook.lead_suggestions(lead, conversation)).ok()?;
        let last = suggest::current(&lists);
        let earlier = lists.iter().filter(|it| !last.contains(it));
        let issues = earlier.flat_map(Suggestion::waiting);
        let issues: Vec<_> = issues.map(|it| format!("#{}", it.read.number)).collect();
        (!issues.is_empty()).then(|| {
            format!(
                "Nook still adds the tasks from {} of an earlier list by itself once it can.",
                issues.join(", ")
            )
        })
    }

    /// Whether `lead` adds the tasks of its lists itself.
    pub(super) fn adds_by_itself(&self, lead: &LeadKey) -> Result<bool, Error> {
        let registry = Registry::load(&self.0.nook)?;
        Ok(registry.lead_may(lead).issues == FromIssues::Add)
    }

    /// Adds what can be added of one `list`. What became of its tasks goes into `did`. Returns what keeps
    /// Nook from the rest, a sentence.
    fn add_of(
        &self,
        lead: &LeadKey,
        owner: &Owner,
        conversation: u32,
        list: &mut Suggestion,
        did: &mut Did,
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
                let text = match task.by_lead.as_deref() {
                    Some(by) if by.by_itself && by.lead == *lead => Some(format!(
                        "{} · from #{issue} · {}",
                        LeadTask::new(&list.project, label, task).line(),
                        one_line(&it.task.reason)
                    )),
                    // The person has chosen it, and has heard of that.
                    Some(by) if by.lead == *lead => None,
                    _ => Some(format!("left out #{issue}: it is task {} already", task.id)),
                };
                did.texts.extend(text.map(|text| (issue, text)));
            } else if let Some(why) = made.refused.get(&issue) {
                is_over.push(it.number);
                did.texts.push((issue, format!("left out #{issue}: {why}")));
                did.refused.push(issue);
            } else if let Some(why) = made.unclear.get(&issue) {
                trouble = Some(format!(
                    "Nook cannot add a task from #{issue} now, and tries it again: {why}."
                ));
            }
        }
        list.to_add.retain(|number| !is_over.contains(number));
        let is_made = |issue| last_task_of(&tasks, issue).is_some();
        if list.tasks.iter().all(|it| is_made(it.read.number)) {
            // Nobody is shown the list itself anymore. What had no room comes back later.
            let left = list.left_out.iter().filter(|it| !it.no_room);
            did.texts.extend(left.map(|it| (it.issue, it.line())));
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
        let waiting = self.count_waiting(lead, |name| owner.has(name))?;
        let room = MOST_WAITING.saturating_sub(waiting);
        if room == 0 || self.is_near_limit(&list.project)? {
            return Ok(Made::default());
        }
        let chosen: Vec<_> = list.waiting().collect();
        self.make(lead, conversation, list, &chosen, Room::For(room))
    }

    /// How many tasks that `lead` has added without being asked wait for their start, over all projects.
    /// Fails if nobody can tell for one that `matters`.
    fn count_waiting(
        &self,
        lead: &LeadKey,
        matters: impl Fn(&ProjectName) -> bool,
    ) -> Result<usize, Error> {
        let mut waiting = 0;
        // Also in a project that has left the group since.
        for project in Registry::load(&self.0.nook)?.projects() {
            let tasks = self.open_store(&project.name).and_then(|it| it.tasks());
            match tasks {
                Ok(tasks) => waiting += waiting_of(lead, &tasks),
                Err(error) if matters(&project.name) => return Err(error),
                Err(error) => {
                    let (project, error) = (&project.name, describe(&error));
                    tracing::warn!(%project, error, "could not count the tasks of a lead");
                }
            }
        }
        Ok(waiting)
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

/// What became of the tasks of a list that Nook adds by itself.
#[derive(Debug, Default)]
struct Did {
    /// What a person reads about each issue.
    texts: Vec<(u64, String)>,
    /// The issues of which no task can be made as the list has it.
    refused: Vec<u64>,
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
