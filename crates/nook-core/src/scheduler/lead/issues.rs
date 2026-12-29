//! The issues that a lead reads, and the tasks that it suggests from them, see [`crate::lead::suggest`].
//!
//! The lead asks with the secret of its program and while it answers a message, as for a plan. What the
//! person chooses comes from the keys that a client sent to the terminal and never from the hook, which a
//! command of the lead could imitate. GitHub and the tasks are asked again then, and one transaction makes
//! the tasks, so an issue that somebody has made a task of meanwhile gets no second one.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use super::add_task::{find, the_only_one};
use super::hear::alone_with;
use super::kept::no_talk;
use super::plan::To;
use super::{Scheduler, describe};
use crate::Error;
use crate::config::load_project;
use crate::event::ByLead;
use crate::github::{GitHub, repository_of};
use crate::issue::counted::{self, Asked, OpenIssues};
use crate::issue::known::IssueRef;
use crate::lead::decide::may_make_task;
use crate::lead::key::LeadKey;
use crate::lead::plan;
use crate::lead::program::Program;
use crate::lead::protocol::{AskedIssues, AskedSuggestion, tasks_in_words};
use crate::lead::record::Record;
use crate::lead::seen::digest;
use crate::lead::suggest::{self, Shown, Suggested, Suggestion};
use crate::operation::{is_id, new_uuid, unknown_secret};
use crate::project::lead_may::FromIssues;
use crate::project::{ProjectName, Registry};
use crate::protocol::Response;
use crate::reach::Reached;
use crate::scheduler::follow::was_given_up;
use crate::scheduler::request::last_task_of;
use crate::scheduler::{Mistake, PlannedTask};
use crate::task::{Task, TaskId};

impl Scheduler {
    /// Reads the open issues that count and are no task yet, for the lead whose program has the hook
    /// secret `secret`. Returns what it is told. Those of which GitHub does not say whether they count
    /// are kept for the person.
    ///
    /// # Errors
    ///
    /// Fails if no lead that runs now has this secret, if the project is not one of the lead, and if
    /// GitHub does not answer.
    pub(crate) async fn read_lead_issues(
        &self,
        secret: &str,
        asked: AskedIssues,
    ) -> Result<String, Error> {
        let lead = self.0.leads.with_secret(secret);
        let (lead, seat, program) = lead.ok_or_else(unknown_secret)?;
        let (of, runs) = (lead.clone(), program.clone());
        // GitHub can take long, and nobody has to wait for that.
        let read = self.blocking(move |this| {
            this.ensure_still_wanted(&of, &runs)?;
            let record = Record::read(&this.0.nook.lead_record(&of))?;
            let project = this.project_of_lead(&of, &record, asked.project_name)?;
            let after = asked.after.unwrap_or(0);
            let mut read = this.issues_that_count(&project.name, Asked::After(after))?;
            let tasks = this.open_store(&project.name)?.tasks()?;
            read.counted
                .retain(|it| last_task_of(&tasks, it.issue.number).is_none());
            let mark = new_uuid().map_err(|error| Error::failed("could not make a mark", error))?;
            let (mut text, given) = suggest::given_text(read.counted, &mark);
            runs.has_read(project.name, asked.after.is_none(), given);
            if !read.others.is_empty() {
                let others = numbers(read.others.iter().copied());
                let _ = writeln!(
                    text,
                    "\nNook leaves these out, because nobody who may write to the repository has \
                     written or chosen them: {others}"
                );
            }
            text += &suggest::tasks_text(&tasks, &mark);
            if read.has_more {
                text += "\nThere are later issues that Nook does not read. Tell the person.\n";
            }
            // The reason is often the same for all of them.
            let mut unclear: BTreeMap<_, Vec<_>> = BTreeMap::new();
            for (number, why) in read.unclear {
                unclear.entry(why).or_default().push(number);
            }
            let unclear = unclear.into_iter().map(|(why, issues)| {
                let issues = numbers(issues.into_iter());
                format!("Nook leaves out {issues} of {}: {why}.", project.label)
            });
            let unclear: Vec<_> = unclear.collect();
            for sentence in &unclear {
                let _ = writeln!(text, "\n{sentence}");
            }
            Ok::<_, Error>((text, unclear))
        });
        let (text, unclear) = read.await?;
        if !unclear.is_empty() {
            let alone = alone_with(&seat, &program).await;
            let alone = alone.ok_or_else(unknown_secret)?;
            self.blocking(move |this| {
                let _alone = alone;
                let file = this.0.nook.lead_record(&lead);
                let mut record = Record::read(&file)?;
                for sentence in unclear {
                    record.say(sentence);
                }
                record.write(&file)
            })
            .await?;
        }
        Ok(text)
    }

    /// Keeps the list `asked` of the lead whose program has the hook secret `secret`, or finds the one
    /// that this call has made before. No task is made. Returns what the lead is told.
    ///
    /// # Errors
    ///
    /// Fails as [`add_lead_task`](Self::add_lead_task) does, if something in the list is not right, and
    /// if one of its issues does not count anymore. No list is kept then.
    pub(crate) async fn suggest_lead_tasks(
        &self,
        secret: &str,
        asked: AskedSuggestion,
    ) -> Result<String, Error> {
        let lead = self.0.leads.with_secret(secret);
        let (lead, seat, program) = lead.ok_or_else(unknown_secret)?;
        let alone = alone_with(&seat, &program).await;
        let alone = alone.ok_or_else(unknown_secret)?;
        self.blocking(move |this| {
            let _alone = alone;
            this.suggest_lead_tasks_now(&lead, &program, asked)
        })
        .await
    }

    fn suggest_lead_tasks_now(
        &self,
        lead: &LeadKey,
        program: &Program,
        asked: AskedSuggestion,
    ) -> Result<String, Error> {
        if !is_id(&asked.call) {
            return Err(Error::other("the ID of the call is none"));
        }
        let record = Record::read(&self.0.nook.lead_record(lead))?;
        let talk = { record.talk.as_ref() }.ok_or_else(|| no_talk(lead, &record))?;
        let conversation = talk.number;
        let file = self.0.nook.lead_suggestions(lead, conversation);
        let mut lists: Vec<Suggestion> = plan::read(&file)?;
        let woken = program.made_woken();
        let call = asked.call.clone();
        self.ensure_still_wanted(lead, program)?;
        // What the person asks for in a message is theirs to choose from, whatever the lead may do.
        let adds = woken.is_some() && self.adds_by_itself(lead)?;
        if lists.iter().all(|it| it.call != asked.call) {
            may_make_task(
                program.hears_messages(),
                program.hears_ends(),
                woken.or(program.made()),
            )?;
            let project = self.project_of_lead(lead, &record, asked.project_name.clone())?;
            let given = program.issues_read(&project.name);
            let mut list = suggest::check(asked, project.name.clone(), &given, &lists)?;
            self.ensure_can_be_made(lead, conversation, &list)?;
            if adds {
                list.to_add = list.tasks.iter().map(|it| it.number).collect();
            }
            let judged = list.judged().map(|issue| (issue, digest(&given[&issue])));
            let judged = judged.collect();
            let taken = suggest::take_over(&mut lists, &list);
            if !adds && !taken.is_empty() {
                // Before the lists, so that nobody loses such a promise without a word.
                let mut record = record;
                record.say(format!(
                    "Nook does not add the tasks from {} by itself anymore, because the lead has listed \
                     these issues for you since.",
                    numbers(taken.into_iter())
                ));
                record.write(&self.0.nook.lead_record(lead))?;
            }
            lists.push(list);
            plan::write(&file, &lists)?;
            program.has_listed();
            self.note_listed(lead, conversation, project.name, judged);
        }
        if adds {
            let troubles = self.add_waiting(lead)?;
            let record = Record::read(&self.0.nook.lead_record(lead))?;
            let said = record.did_with(conversation, &call);
            let waits = self.suggestions_that_wait(lead, conversation, To::Person);
            let now: Vec<_> = said.into_iter().chain(troubles).chain(waits).collect();
            return Ok(format!(
                "The list is kept, and Nook adds its tasks itself. Never make them yourself. What the \
                 person reads of that now:\n{}",
                now.join("\n")
            ));
        }
        let list = self.suggestions_that_wait(lead, conversation, To::Person);
        Ok(format!(
            "The list is kept, and no task is made. Write exactly this to the person:\n{}\nNook adds what \
             they choose when they type the numbers, and tells you so with their message. Never make these \
             tasks yourself.",
            list.join("\n")
        ))
    }

    /// Fails if `program` answers a message of Nook and the person has turned that off since.
    fn ensure_still_wanted(&self, lead: &LeadKey, program: &Program) -> Result<(), Error> {
        let may = Registry::load(&self.0.nook)?.lead_may(lead);
        if program.made_woken().is_some() && may.issues == FromIssues::Off {
            return Err(Error::other(
                "the person has turned off that you do this without being asked, so do nothing more",
            ));
        }
        let turn = self.0.leads.wakes().turn(lead);
        if program.woken_at().is_some_and(|at| at != turn) {
            // A list that was meant for the person to choose from must not become tasks.
            return Err(Error::other(
                "the person has changed what you do without being asked, so do nothing more; Nook tells \
                 you of the issues again",
            ));
        }
        Ok(())
    }

    /// Fails if one of the tasks of `list` could not be made now, so that a person can choose each one.
    fn ensure_can_be_made(
        &self,
        lead: &LeadKey,
        conversation: u32,
        list: &Suggestion,
    ) -> Result<(), Error> {
        let all: Vec<_> = list.tasks.iter().collect();
        let Now {
            mut refused,
            unclear,
            blocked_by,
        } = self.changed_since(&list.project, &all)?;
        refused.extend(unclear);
        let planned = if refused.is_empty() {
            let tasks = self.open_store(&list.project)?.tasks()?;
            refuse_without_hope(&all, &tasks, &mut refused);
            suggest::ready(&all, &blocked_by, &mut refused, |issue| {
                to_wait_for(&tasks, issue)
            })?
        } else {
            Vec::new()
        };
        if refused.is_empty() && !planned.is_empty() {
            let by_lead = by_lead(lead, conversation, list, &planned, Room::Any);
            let checked =
                self.request_all_now(&list.project, &planned, true, None, Some(&by_lead), true)?;
            if let Response::TasksRefused { mistakes } = checked {
                refused = why_refused(&planned, mistakes)?;
            }
        }
        let refused = refused.into_iter();
        let refused: Vec<_> = refused
            .map(|(issue, why)| format!("issue #{issue}: {why}"))
            .collect();
        if refused.is_empty() {
            return Ok(());
        }
        Err(Error::other(format!(
            "{}; read the issues again if one has changed",
            refused.join("; ")
        )))
    }

    /// Adds the tasks with these `numbers` of the lists of `lead` in this `conversation`, which the
    /// person has typed. Returns what became of it, each a sentence. There is none if the lead has
    /// suggested nothing.
    pub(super) fn add_suggested(
        &self,
        lead: &LeadKey,
        conversation: u32,
        numbers: &[u32],
    ) -> Vec<String> {
        let file = self.0.nook.lead_suggestions(lead, conversation);
        let lists: Vec<Suggestion> = match plan::read(&file) {
            Ok(lists) if lists.is_empty() => return Vec::new(),
            Ok(lists) => lists,
            Err(error) => return vec![format!("Nook has added no task: {}.", describe(&error))],
        };
        let current = suggest::current(&lists);
        let is_there = |number: &u32| {
            { current.iter() }.any(|list| list.tasks.iter().any(|it| it.number == *number))
        };
        let unknown = numbers.iter().filter(|number| !is_there(number));
        let mut said: Vec<_> = unknown
            .map(|number| format!("Nook has added nothing for {number}, which no last list has."))
            .collect();
        for list in &current {
            let chosen = list.tasks.iter().filter(|it| numbers.contains(&it.number));
            let chosen: Vec<_> = chosen.collect();
            if chosen.is_empty() {
                continue;
            }
            match self.make(lead, conversation, list, &chosen, Room::Any) {
                Ok(made) => said.extend(made.sentences()),
                Err(error) => said.push(format!(
                    "Nook has added no task from the issues {}: {}.",
                    of_chosen(&chosen),
                    describe(&error)
                )),
            }
        }
        said
    }

    /// Adds what can be added of the `chosen` ones of `list` in one step, as far as there is `room`. One
    /// that cannot keeps none of the others from it, unless they come after it.
    pub(super) fn make(
        &self,
        lead: &LeadKey,
        conversation: u32,
        list: &Suggestion,
        chosen: &[&Suggested],
        room: Room,
    ) -> Result<Made, Error> {
        let project = &list.project;
        let label = { lead.owner(&Registry::load(&self.0.nook)?)? }.label;
        let Now {
            mut refused,
            mut unclear,
            blocked_by,
        } = self.changed_since(project, chosen)?;
        if room == Room::Any {
            refused.append(&mut unclear);
        }
        let mut made = Vec::new();
        loop {
            let tasks = self.open_store(project)?.tasks()?;
            refuse_without_hope(chosen, &tasks, &mut refused);
            let goes = chosen.iter().copied();
            let goes = goes.filter(|it| !refused.contains_key(&it.read.number));
            let goes = match room {
                Room::Any => goes.collect(),
                Room::For(room) => {
                    let (held, left): (Vec<_>, _) =
                        goes.partition(|it| unclear.contains_key(&it.read.number));
                    suggest::first_of(left, &held, &blocked_by, room)
                }
            };
            if goes.is_empty() {
                break;
            }
            let planned = suggest::ready(&goes, &blocked_by, &mut refused, |issue| {
                to_wait_for(&tasks, issue)
            })?;
            if planned.is_empty() {
                // All of them are refused by now, and there can be room for others.
                continue;
            }
            let by_lead = ByLead {
                label: label.clone(),
                ..by_lead(lead, conversation, list, &planned, room)
            };
            match self.request_all_now(project, &planned, false, None, Some(&by_lead), true)? {
                Response::TasksRequested { tasks } => {
                    let tasks = tasks.iter().map(|it| it.task.id);
                    made = tasks
                        .zip({ planned.iter() }.filter_map(|it| it.issue))
                        .collect();
                    break;
                }
                Response::TasksRefused { mistakes } => {
                    refused.append(&mut why_refused(&planned, mistakes)?);
                }
                _ => return Err(Error::other("the queue gave no answer to that")),
            }
        }
        Ok(Made {
            tasks: made,
            refused,
            unclear,
        })
    }

    /// What became of the issues of the `suggested` tasks of `project` since the lead read them.
    fn changed_since(&self, project: &ProjectName, suggested: &[&Suggested]) -> Result<Now, Error> {
        let mut looked = Now::default();
        if suggested.is_empty() {
            return Ok(looked);
        }
        let numbers: Vec<_> = suggested.iter().map(|it| it.read.number).collect();
        let now = self.issues_that_count(project, Asked::These(&numbers))?;
        let tasks = self.open_store(project)?.tasks()?;
        let mut unclear: BTreeMap<_, _> = now.unclear.into_iter().collect();
        for it in suggested {
            let number = it.read.number;
            let found = now.counted.iter().find(|it| it.issue.number == number);
            let why = match (last_task_of(&tasks, number), found) {
                (Some(task), _) => is_task_already(task),
                (None, Some(found)) if found.issue.has_text_of(&it.read) => {
                    looked.blocked_by.insert(number, found.blocked_by.clone());
                    continue;
                }
                (None, Some(_)) => "its text changed after the lead read it".to_owned(),
                (None, None) if unclear.contains_key(&number) => {
                    looked.unclear.extend(unclear.remove_entry(&number));
                    continue;
                }
                (None, None) if now.others.contains(&number) => {
                    "nobody who may write to the repository has written or chosen it as it is now"
                        .to_owned()
                }
                (None, None) => NOT_OPEN.to_owned(),
            };
            looked.refused.insert(number, why);
        }
        Ok(looked)
    }

    /// The open issues of `project` that are `asked` for, and which of them count.
    pub(super) fn issues_that_count(
        &self,
        project: &ProjectName,
        asked: Asked<'_>,
    ) -> Result<OpenIssues, Error> {
        let (registered, loaded) = load_project(&self.0.nook, project)?;
        let repository = repository_of(&registered.git_dir)?;
        let github = GitHub {
            environment: &self.0.environment,
            repository: &repository,
        };
        counted::read(&github, &loaded.config.issue_labels.task, asked)
    }

    /// The project that `lead` has `asked` for, if its conversation knows it and it is still one of it.
    fn project_of_lead(
        &self,
        lead: &LeadKey,
        record: &Record,
        asked: Option<String>,
    ) -> Result<Reached, Error> {
        let talk = { record.talk.as_ref() }.ok_or_else(|| no_talk(lead, record))?;
        let registry = Registry::load(&self.0.nook)?;
        let mut owner = lead.owner(&registry)?;
        let Some(asked) = asked else {
            return the_only_one(lead, &owner);
        };
        // One that has joined since is there from the next start on.
        owner
            .projects
            .retain(|it| talk.projects.iter().any(|known| known.name == it.name));
        find(lead, &owner, &registry, &talk.projects, &asked)
    }

    /// The lists of `lead` in this `conversation` of which the person can still choose something, or in
    /// which no task was, each line for itself. The lead itself hears again only what can be chosen. If
    /// nobody can tell, a sentence says that.
    pub(super) fn suggestions_that_wait(
        &self,
        lead: &LeadKey,
        conversation: u32,
        to: To,
    ) -> Vec<String> {
        let mut lines = self.each_list(lead, conversation, |list, shown, is_task| match to {
            To::Person => suggest::lines(list, shown, is_task),
            To::Lead => suggest::short_lines(list, shown.label, is_task),
        });
        if let To::Person = to {
            lines.extend(self.still_adds(lead, conversation));
        }
        lines
    }

    /// The lists of `lead` in the conversation that goes on, with the whole text of each issue of which
    /// the person can still choose the task, and with the whole prompt. The text can have any characters
    /// in it.
    ///
    /// # Errors
    ///
    /// Fails if there is no such project or group, or no conversation goes on.
    pub(crate) async fn lead_suggestions(&self, lead: LeadKey) -> Result<String, Error> {
        self.blocking(move |this| {
            lead.owner(&Registry::load(&this.0.nook)?)?;
            let mut record = Record::read(&this.0.nook.lead_record(&lead))?;
            // A start that failed can still be there.
            record.take_back();
            let talk = record.talk.as_ref().filter(|_| !record.is_removed);
            let talk = talk.ok_or_else(|| no_talk(&lead, &record))?;
            let lists = this.each_list(&lead, talk.number, |list, shown, is_task| {
                suggest::whole(list, shown, is_task).into_iter().collect()
            });
            if lists.is_empty() {
                return Ok(NONE_WAITS.to_owned());
            }
            Ok(lists.join("\n\n"))
        })
        .await
    }

    /// What `says` gives for each last list of `lead` in this `conversation`, with what tells whether an
    /// issue is a task by now. If nobody can tell, a sentence says that.
    fn each_list(
        &self,
        lead: &LeadKey,
        conversation: u32,
        says: impl Fn(&Suggestion, Shown<'_>, &dyn Fn(u64) -> bool) -> Vec<String>,
    ) -> Vec<String> {
        let unknown = |error: &Error| {
            let error = describe(error);
            format!("Nook cannot tell now which tasks the lead has suggested: {error}.")
        };
        let file = self.0.nook.lead_suggestions(lead, conversation);
        let read = plan::read(&file).and_then(|lists: Vec<Suggestion>| {
            // Most conversations have none.
            if lists.is_empty() {
                return Ok((lists, Vec::new(), false));
            }
            let registry = Registry::load(&self.0.nook)?;
            let adds = registry.lead_may(lead).issues == FromIssues::Add;
            Ok((lists, lead.owner(&registry)?.projects, adds))
        });
        let (lists, projects, adds) = match read {
            Ok(read) => read,
            Err(error) => return vec![unknown(&error)],
        };
        let command = format!("{} suggestions", lead.command());
        let mut lines = Vec::new();
        for list in suggest::current(&lists) {
            if list.tasks.is_empty() && list.left_out.is_empty() {
                continue;
            }
            let project = projects.iter().find(|it| it.name == list.project);
            let Some(Reached { label, .. }) = project else {
                continue;
            };
            let shown = Shown {
                label,
                command: &command,
                adds,
            };
            // One project that cannot be read hides no list of another.
            match { self.open_store(&list.project) }.and_then(|store| store.tasks()) {
                Ok(tasks) => {
                    let is_task = |issue| last_task_of(&tasks, issue).is_some();
                    lines.extend(says(list, shown, &is_task));
                }
                Err(error) => lines.push(unknown(&error)),
            }
        }
        lines
    }
}

/// What a person reads who asks for the lists if there is none.
const NONE_WAITS: &str = "The lead has suggested no task that you can still choose. Ask it which issues \
                          can begin, and it does.";

/// What became of the issues of a list.
#[derive(Default)]
struct Now {
    /// Those that cannot become a task, and why: one is a task already, is not open or does not count
    /// anymore, or is not as the lead has read it.
    refused: BTreeMap<u64, String>,
    /// Those of which GitHub does not say now whether they count, and why.
    unclear: BTreeMap<u64, String>,
    /// The open issues that block each of the others now.
    blocked_by: BTreeMap<u64, Vec<IssueRef>>,
}

/// How many tasks may be made of a list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Room {
    /// All that the person has chosen.
    Any,
    /// So many, because nobody has asked for them.
    For(usize),
}

/// What became of the tasks of a list.
#[derive(Debug, Default)]
pub(super) struct Made {
    /// The new tasks, each with its issue.
    tasks: Vec<(TaskId, u64)>,
    /// The issues that got none, and why.
    pub(super) refused: BTreeMap<u64, String>,
    /// Those that can still get one, but not now, and why.
    pub(super) unclear: BTreeMap<u64, String>,
}

impl Made {
    /// The same for the person who has chosen them.
    fn sentences(self) -> Vec<String> {
        let (tasks, issues): (Vec<_>, Vec<_>) = self.tasks.into_iter().unzip();
        let made = (!tasks.is_empty()).then(|| {
            let (made, from) = (tasks_in_words(&tasks), numbers(issues.into_iter()));
            format!("Nook has added {made} from the issues {from}.")
        });
        let refused = self.refused.into_iter();
        let refused =
            refused.map(|(issue, why)| format!("No task was made of issue #{issue}: {why}."));
        made.into_iter().chain(refused).collect()
    }
}

/// Puts into `refused` which of the `chosen` ones come after one of the `tasks` that is never done, or
/// that is not there. They would wait for ever.
fn refuse_without_hope(chosen: &[&Suggested], tasks: &[Task], refused: &mut BTreeMap<u64, String>) {
    for it in chosen {
        let can_be_done = |on: &&TaskId| {
            let task = tasks.iter().find(|task| task.id == **on);
            task.is_some_and(can_be_done)
        };
        if let Some(on) = it.task.after_tasks.iter().find(|on| !can_be_done(on)) {
            let why = format!("it comes after task {on}, which is not there or cannot be done");
            refused.entry(it.read.number).or_insert(why);
        }
    }
}

/// Whether what comes after `task` does not wait for ever.
fn can_be_done(task: &Task) -> bool {
    !was_given_up(task) && task.stuck_behind().is_empty()
}

/// The task of `issue` that another one can wait for. What comes after one that is never done would wait
/// for ever.
fn to_wait_for(tasks: &[Task], issue: u64) -> Option<TaskId> {
    let task = last_task_of(tasks, issue)?;
    can_be_done(task).then_some(task.id)
}

/// Who has made the tasks `planned` from `list`. The first of them is in its ID, because the person can
/// choose the others of the list later, and an issue that is a task never gets another one.
fn by_lead(
    lead: &LeadKey,
    conversation: u32,
    list: &Suggestion,
    planned: &[PlannedTask],
    room: Room,
) -> ByLead {
    let first = planned.first().and_then(|it| it.issue);
    let by_itself = room != Room::Any;
    // The person knows why they chose one.
    let reasons = list.tasks.iter().filter(|_| by_itself);
    let reasons = reasons.map(|it| (it.read.number, it.task.reason.clone()));
    ByLead {
        lead: lead.clone(),
        label: String::new(),
        conversation,
        call: format!("{}-{}", list.call, first.unwrap_or_default()),
        by_itself,
        reason: None,
        reasons: reasons.collect(),
    }
}

/// What the `mistakes` say about the issue of each of the tasks `planned`.
///
/// # Errors
///
/// Fails if none of them is about one, so that nobody asks for the same ones again and again.
fn why_refused(
    planned: &[PlannedTask],
    mistakes: Vec<Mistake>,
) -> Result<BTreeMap<u64, String>, Error> {
    let of_issues = mistakes.into_iter().filter_map(|mistake| {
        let issue = planned.get(mistake.task)?.issue?;
        Some((issue, mistake.message))
    });
    let refused: BTreeMap<_, _> = of_issues.collect();
    if refused.is_empty() {
        return Err(Error::other("Nook cannot tell what is wrong with them"));
    }
    Ok(refused)
}

/// Why an issue that somebody has closed or moved gets no task.
pub(in crate::scheduler) const NOT_OPEN: &str = "it is not open anymore";

/// Why an issue that is `task` already gets no other one.
pub(in crate::scheduler) fn is_task_already(task: &Task) -> String {
    format!("it is task {} already", task.id)
}

fn numbers(issues: impl Iterator<Item = u64>) -> String {
    let issues: Vec<_> = issues.map(|number| format!("#{number}")).collect();
    issues.join(", ")
}

fn of_chosen(chosen: &[&Suggested]) -> String {
    numbers(chosen.iter().map(|it| it.read.number))
}

#[cfg(test)]
pub(super) mod tests;
