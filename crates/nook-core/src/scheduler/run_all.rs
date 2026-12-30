//! Creating several tasks that can need each other, all of them or none, and changing those of a
//! file that was given before in the same way.
//!
//! Everything is checked before anything is recorded, so that the user hears of every mistake
//! at once. The tasks are then created and changed in one transaction. Each one is Waiting or
//! Queued in it, and the queue starts the first ones afterwards, by the same rule as always.

mod apply;

use std::collections::{BTreeMap, HashMap};
use std::fmt;

use serde::{Deserialize, Serialize};

use self::apply::Apply;
use super::Scheduler;
use super::lead::{NOT_OPEN, ensure_may_add, is_task_already};
use super::request::{last_task_of, names_of_tasks};
use crate::Error;
use crate::branch::{BranchName, known_names};
use crate::config::{Config, load_project};
use crate::error::describe;
use crate::event::ByLead;
use crate::file_plan::{FilePlan, GivenFile, Key, Step};
use crate::hold::{self, Hold};
use crate::issue::{self, Issue, NamedIssue};
use crate::lead::plan::made_by;
use crate::lead::protocol::tasks_in_words;
use crate::pattern::PathPattern;
use crate::project::{Project, ProjectName, Registry};
#[cfg(doc)]
use crate::protocol::Request;
use crate::protocol::Response;
use crate::queue::Priority;
use crate::reach::Reach;
use crate::status::TaskReport;
use crate::task::{Task, TaskId, TaskTitle};

/// One of the tasks that a client asks for with [`Request::RunAll`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlannedTask {
    /// What the others in the list call it. The task of a [file](GivenFile) is found again by it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// What the agent is asked to do. With an `issue`, it comes after the text of that, and
    /// can be missing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt: Option<String>,
    /// The number of the issue on GitHub that the task starts from. The daemon reads it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub issue: Option<u64>,
    /// The `issue` as the person has read it, if they did. It is a mistake if its text is
    /// another one by now, so that no agent gets a text that they have not seen.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub read: Option<Issue>,
    /// What has to be done before it starts.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub after: Vec<Needed>,
    /// As in [`NewTask`](super::NewTask), and so are the others below.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub scope: Vec<PathPattern>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<TaskTitle>,
    #[serde(default, skip_serializing_if = "Priority::is_normal")]
    pub priority: Priority,
}

/// A task that one of the list needs: a number or a string in JSON.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Needed {
    /// One that exists already.
    Task(TaskId),
    /// The one with this name in the list.
    Name(String),
}

/// Writes it as the file does.
impl fmt::Display for Needed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Task(id) => id.fmt(f),
            Self::Name(name) => write!(f, "{name:?}"),
        }
    }
}

/// Why none of the tasks can be created. There can be several.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Mistake {
    /// The place in the list of the task that it is about, from 0. The place after the last one
    /// if it is about a task that is not in the list.
    pub task: usize,
    pub field: Field,
    /// A sentence for a person.
    pub message: String,
}

/// The field of a [`PlannedTask`] that a mistake is in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Field {
    Name,
    Prompt,
    Issue,
    /// The one at this place in `after`, from 0.
    After(usize),
    Branch,
    Agent,
}

/// A task that was created, or how it would be.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RequestedTask {
    #[serde(flatten)]
    pub task: TaskReport,
    /// Its title, as [`Task::title`] gives it.
    pub title: String,
    /// Whether it is from an issue that is closed.
    pub is_issue_closed: bool,
    /// Whether the lead of a group has drafted it, and its agent cannot be given the other projects.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub lacks_others: bool,
}

/// Why the agent of a task from the lead of a group reads less than that lead.
pub(super) const LACKS_OTHERS: &str = "its agent reads only its own project, because Nook cannot give \
                                       the others to an agent of its kind";

impl RequestedTask {
    /// What its agent cannot do that the lead that drafted it can expect of it, if there is something.
    #[must_use]
    pub fn limit(&self) -> Option<String> {
        self.lacks_others
            .then(|| format!("{}: {LACKS_OTHERS}", self.title))
    }
}

/// What is known about a planned task once its fields are checked. What is wrong is missing, and
/// so is what the task keeps.
#[derive(Default)]
struct Checked {
    agent: Option<String>,
    /// The name that the user gave.
    branch: Option<BranchName>,
    issue: Option<NamedIssue>,
}

#[derive(Default)]
struct Mistakes(Vec<Mistake>);

impl Mistakes {
    fn add(&mut self, task: usize, field: Field, message: impl Into<String>) {
        self.0.push(Mistake {
            task,
            field,
            message: message.into(),
        });
    }

    /// What `result` has, or `None` after noting its error.
    fn take<T>(&mut self, task: usize, field: Field, result: Result<T, Error>) -> Option<T> {
        result
            .map_err(|error| self.add(task, field, describe(&error)))
            .ok()
    }
}

impl Scheduler {
    /// Creates `tasks`, all of them or none, and answers with them in the same order without
    /// waiting for them, or with every mistake in them. With `only_check`, nothing is recorded,
    /// and the tasks are told as they would be before the first one starts.
    ///
    /// If they are from a `file` that was given before, applies what is different in it since,
    /// also all of it or nothing, if the user has seen just that. Otherwise tells what it is.
    ///
    /// # Errors
    ///
    /// Fails if there is no task, if Git is too old, once the scheduler is closed, if there is
    /// no such project, and if its configuration, its repository, or its event store cannot be
    /// used.
    pub(crate) async fn request_all(
        &self,
        project: ProjectName,
        tasks: Vec<PlannedTask>,
        only_check: bool,
        file: Option<GivenFile>,
    ) -> Result<Response, Error> {
        self.blocking(move |this| {
            this.request_all_now(&project, &tasks, only_check, file.as_ref(), None, false)
        })
        .await
    }

    /// The same. The tasks of a plan that a lead has drafted are `by_lead`, whose call makes them only
    /// once. With `only_new_issues`, an issue that is a task already or closed is a mistake.
    pub(super) fn request_all_now(
        &self,
        project: &ProjectName,
        tasks: &[PlannedTask],
        only_check: bool,
        file: Option<&GivenFile>,
        by_lead: Option<&ByLead>,
        only_new_issues: bool,
    ) -> Result<Response, Error> {
        if tasks.is_empty() {
            return Err(Error::other("there is no task to create"));
        }
        let (registered, loaded) = &load_project(&self.0.nook, project)?;
        self.ensure_git(&loaded.config)?;
        let plan = FilePlan::of(file, tasks, &self.open_store(project)?.tasks()?);
        let mut mistakes = Mistakes::default();
        let needs = needs(tasks, &mut mistakes);
        let checked = self.check_all(registered, &loaded.config, (tasks, &plan), &mut mistakes);
        let mut used = known_names(&registered.git_dir)?;
        // As for a single task, this is before `running` is locked.
        let mut store = if only_check || !mistakes.0.is_empty() {
            self.0.stores.open_to_check(project)?
        } else {
            self.0.stores.create(project)?
        };
        let short = self.measure(registered, &loaded.config);
        let mut guard = self.running();
        let running = guard.as_mut().ok_or_else(Error::daemon_stopping)?;
        // As for a single task, neither the project nor a name can be taken away from here on.
        let registry = Registry::load(&self.0.nook)?;
        registry.find_by_name(project)?;
        let others = by_lead.map_or(Ok(None), |by| by.lead.reach(&registry, project))?;
        let reaches = reaches(others.as_ref(), project, &loaded.config, &checked)?;
        let names = names_of_tasks(&store)?;
        let limits = running.limits(&loaded.config, &short);
        let closed_issues = closed_among(&checked);

        // GitHub can have taken long to answer. Another client can have given the file since, a
        // task can have started, and somebody can have changed one. From here on nobody can.
        let mut attempt = store.attempt()?;
        let before = attempt.tasks().clone();
        ensure_lead_adds(&registry, by_lead, &before, tasks.len())?;
        let now = FilePlan::of(file, tasks, before.values());
        let difference = now.steps();
        // With a mistake, nothing is applied anyway, and the user has to hear of that first.
        if difference != plan.steps() && mistakes.0.is_empty() {
            return Ok(Response::FileDiffers {
                difference,
                closed_issues,
            });
        }
        let new_of = if only_new_issues { tasks } else { &[] };
        check_new_issues(new_of, &before, &closed_issues, &mut mistakes);
        check_existing(tasks, &before, &mut mistakes);
        let keeps = before
            .values()
            .filter(|task| !now.frees_branch(task.id, tasks));
        check_branches(&checked, keeps, &used, &mut mistakes);
        used.extend(names);
        for branch in checked.iter().filter_map(|task| task.branch.as_ref()) {
            used.extend([branch.as_str().to_owned(), branch.dir_name()]);
        }
        let order = creation_order(&needs, |place| now.entries[place].0.is_some());
        let first = attempt.next_id();
        let ids = now.entries.iter().map(|(task, _)| task.unwrap_or(first));
        let mut ids: Vec<_> = ids.collect();
        for (id, &place) in (first.get()..).zip(&order) {
            ids[place] = TaskId::new(id).expect("it is not 0");
        }
        let hold = hold::by_limits(&limits, &before, None).unwrap_or(Hold::Others);
        let waits = format!("waiting {}", hold.why(&limits));
        let mut apply = Apply {
            scheduler: self,
            project,
            file,
            tasks,
            plan: &now,
            checked: &checked,
            by_lead,
            has_others: others.is_some(),
            reaches,
            ids,
            before,
            used,
        };
        // Also if there is a mistake already, because this finds more of them.
        attempt.add(apply.events(&order, &waits)?)?;
        apply.check_prompts(attempt.tasks(), &mut mistakes);
        apply.check_waits(attempt.tasks(), &mut mistakes);
        let mistakes = mistakes.0;
        if !mistakes.is_empty() {
            return Ok(if now.is_new {
                Response::TasksRefused { mistakes }
            } else {
                Response::FileRefused { mistakes }
            });
        }
        let is_seen = file.is_some_and(|file| file.seen.as_ref() == Some(&difference));
        if !now.is_new && (only_check || !is_seen) {
            return Ok(Response::FileDiffers {
                difference,
                closed_issues,
            });
        }

        let then = attempt.tasks().clone();
        if only_check {
            drop(attempt);
        } else {
            attempt.record()?;
            drop(guard);
            // A task that never ran leaves nothing behind that would have to be looked for.
            self.after_closing(project, false);
        }
        Ok(apply.answer(|id| {
            let recorded = (!only_check).then(|| store.task(id));
            // Once they are recorded, the request did not fail, whatever is read now.
            { recorded.and_then(Result::ok) }.unwrap_or_else(|| then[&id].clone())
        }))
    }

    /// Checks what does not depend on the other tasks in each entry that is to be applied.
    fn check_all(
        &self,
        project: &Project,
        config: &Config,
        (tasks, plan): (&[PlannedTask], &FilePlan),
        mistakes: &mut Mistakes,
    ) -> Vec<Checked> {
        let mut checked = Vec::new();
        for (place, (task, (_, step))) in tasks.iter().zip(&plan.entries).enumerate() {
            // Nothing happens to a task that stays as it is, so nothing can be wrong.
            let step = step.as_ref().filter(|step| !step.keeps());
            checked.push(step.map_or_else(Checked::default, |step| {
                let agent = config.agent(task.agent.as_deref());
                let agent = agent.map(|agent| agent.name.clone());
                let agent = mistakes.take(place, Field::Agent, agent);
                self.check(project, agent, place, (task, step), mistakes)
            }));
        }
        checked
    }

    /// Checks one of them, and reads the issue if it is another one than before.
    /// `agent` is the agent of the task, if there is one.
    fn check(
        &self,
        Project { git_dir, .. }: &Project,
        agent: Option<String>,
        place: usize,
        (task, step): (&PlannedTask, &Step),
        mistakes: &mut Mistakes,
    ) -> Checked {
        let branch = { task.branch.as_ref() }.and_then(|name| {
            let parsed = BranchName::parse(git_dir, name);
            mistakes.take(place, Field::Branch, parsed)
        });
        let branch = branch.filter(|_| step.names_branch(task));
        let number = task.issue.filter(|_| step.sets(&[Key::Issue]));
        let issue = number.and_then(|number| {
            let named = issue::named_issue(git_dir, &self.0.environment, number);
            let NamedIssue { issue, is_closed } = mistakes.take(place, Field::Issue, named)?;
            let issue = issue.cleaned();
            if { task.read.as_ref() }.is_some_and(|read| !read.has_text_of(&issue)) {
                let message = format!("the text of issue #{number} changed after you read it");
                mistakes.add(place, Field::Issue, message);
            }
            Some(NamedIssue { issue, is_closed })
        });
        let written = task.prompt.as_deref();
        if written.is_some_and(|prompt| prompt.trim().is_empty()) {
            mistakes.add(place, Field::Prompt, "the prompt is empty");
        } else if written.is_none() && task.issue.is_none() {
            mistakes.add(
                place,
                Field::Prompt,
                "the task needs a `prompt` or an `issue`",
            );
        }
        Checked {
            agent,
            branch,
            issue,
        }
    }
}

/// What the agent of each `checked` task reads: the `others` of the lead that has drafted them, if there
/// are some and the agent can be given them.
fn reaches(
    others: Option<&Reach>,
    project: &ProjectName,
    config: &Config,
    checked: &[Checked],
) -> Result<Vec<Option<Reach>>, Error> {
    let reaches = checked.iter().map(|task| {
        let (Some(others), Some(agent)) = (others, &task.agent) else {
            return Ok(None);
        };
        let agent = config.agent(Some(agent))?;
        let can_read = others.check(project, agent).is_ok();
        Ok(can_read.then(|| others.clone()))
    });
    reaches.collect()
}

/// Fails if `by_lead` may not add so many `more` tasks to those that are `there`.
fn ensure_lead_adds(
    registry: &Registry,
    by_lead: Option<&ByLead>,
    there: &BTreeMap<TaskId, Task>,
    more: usize,
) -> Result<(), Error> {
    ensure_not_made(there, by_lead)?;
    ensure_may_add(registry, by_lead, there.values(), more)
}

/// Fails if the plan of `by_lead` has its tasks `there` already, such as after two clients agreed to it.
fn ensure_not_made(there: &BTreeMap<TaskId, Task>, by_lead: Option<&ByLead>) -> Result<(), Error> {
    let made = by_lead.map_or_default(|it| made_by(there.values(), it));
    if made.is_empty() {
        return Ok(());
    }
    let tasks = tasks_in_words(&made);
    Err(Error::other(format!(
        "this plan was added already, as {tasks}"
    )))
}

/// The places of the tasks in the list that each of `tasks` needs. Notes a name that two have
/// or none.
fn needs(tasks: &[PlannedTask], mistakes: &mut Mistakes) -> Vec<Vec<usize>> {
    let mut places = HashMap::new();
    for (place, task) in tasks.iter().enumerate() {
        let Some(name) = task.name.as_deref() else {
            continue;
        };
        if places.contains_key(name) {
            let message = format!("another task has the name {name:?} already");
            mistakes.add(place, Field::Name, message);
        } else {
            places.insert(name, place);
        }
    }
    let mut needs = Vec::new();
    for (place, task) in tasks.iter().enumerate() {
        let mut needed = Vec::new();
        for (index, on) in task.after.iter().enumerate() {
            let Needed::Name(name) = on else {
                continue;
            };
            if let Some(&on) = places.get(name.as_str()) {
                needed.push(on);
            } else {
                let message = format!(
                    "no task has the name {name:?}; one that exists already is named by its \
                     number, without quotes"
                );
                mistakes.add(place, Field::After(index), message);
            }
        }
        needs.push(needed);
    }
    needs
}

/// The places of the tasks that are not there, in an order in which each one comes after all that
/// it needs, and otherwise as in the list. If some need each other, they come in any order after
/// the others, and are never recorded.
fn creation_order(needs: &[Vec<usize>], is_there: impl Fn(usize) -> bool) -> Vec<usize> {
    let mut order = Vec::new();
    let mut is_placed: Vec<_> = (0..needs.len()).map(is_there).collect();
    let next = |is_placed: &[bool]| {
        let left = (0..needs.len()).filter(|&place| !is_placed[place]);
        left.min_by_key(|&place| !needs[place].iter().all(|&on| is_placed[on]))
    };
    while let Some(place) = next(&is_placed) {
        is_placed[place] = true;
        order.push(place);
    }
    order
}

/// The issues of the `checked` tasks that are closed on GitHub.
fn closed_among(checked: &[Checked]) -> Vec<u64> {
    let issues = checked.iter().filter_map(|task| task.issue.as_ref());
    let closed = issues.filter(|issue| issue.is_closed);
    closed.map(|named| named.issue.number).collect()
}

/// Notes each issue that is one of the `closed` ones, or of which one of the tasks `there` was made, even if
/// that is over.
fn check_new_issues(
    tasks: &[PlannedTask],
    there: &BTreeMap<TaskId, Task>,
    closed: &[u64],
    mistakes: &mut Mistakes,
) {
    let there: Vec<_> = there.values().cloned().collect();
    for (place, task) in tasks.iter().enumerate() {
        let Some(issue) = task.issue else { continue };
        if let Some(made) = last_task_of(&there, issue) {
            mistakes.add(place, Field::Issue, is_task_already(made));
        } else if closed.contains(&issue) {
            mistakes.add(place, Field::Issue, NOT_OPEN);
        }
    }
}

/// Notes each number that no task in `there` has.
fn check_existing(tasks: &[PlannedTask], there: &BTreeMap<TaskId, Task>, mistakes: &mut Mistakes) {
    for (place, task) in tasks.iter().enumerate() {
        for (index, on) in task.after.iter().enumerate() {
            if let &Needed::Task(id) = on
                && !there.contains_key(&id)
            {
                let message = Error::TaskNotFound { id }.to_string();
                mistakes.add(place, Field::After(index), message);
            }
        }
    }
}

/// Notes each branch that the user named and that cannot be created next to the others: those
/// of the open tasks in `there`, the `known` ones of the repository, and those before it in
/// the list.
fn check_branches<'a>(
    checked: &[Checked],
    there: impl Iterator<Item = &'a Task>,
    known: &[String],
    mistakes: &mut Mistakes,
) {
    let mut of_tasks: Vec<_> = there
        .filter(|task| !task.state.is_closed())
        .map(|task| (task.branch.clone(), format!("used by task {}", task.id)))
        .collect();
    for (place, task) in checked.iter().enumerate() {
        let Some(branch) = &task.branch else {
            continue;
        };
        let name = branch.as_str();
        let directory = branch.dir_name();
        // The worktrees of `fix/login` and `fix-login` would be the same directory.
        let of_task = of_tasks.iter().find(|(other, _)| {
            branch.excludes(other) || directory.eq_ignore_ascii_case(&other.replace('/', "-"))
        });
        let taken = of_task.map(|(other, by)| (other, by.as_str())).or_else(|| {
            let other = known.iter().find(|other| branch.excludes(other));
            other.map(|other| (other, "in the repository"))
        });
        if let Some((other, taken)) = taken {
            let message = if name == other {
                format!("the branch {name:?} is already {taken}")
            } else {
                format!("the branch {name:?} cannot be next to {other:?}, which is already {taken}")
            };
            mistakes.add(place, Field::Branch, message);
        }
        of_tasks.push((
            name.to_owned(),
            "used by another task of the list".to_owned(),
        ));
    }
}

#[cfg(test)]
mod tests;
