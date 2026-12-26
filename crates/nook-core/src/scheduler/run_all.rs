//! Creating several tasks that can need each other, all of them or none.
//!
//! Everything is checked before anything is recorded, so that the user hears of every mistake
//! at once. The tasks are then created in one transaction. Each one is Waiting or Queued in
//! it, and the queue starts the first ones afterwards, by the same rule as always.

use std::collections::{BTreeSet, HashMap};

use serde::{Deserialize, Serialize};

use super::Scheduler;
use super::request::names_of_tasks;
use crate::branch::{BranchName, known_names};
use crate::config::load_project;
use crate::error::describe;
use crate::event::TaskCreated;
use crate::hold::{self, Hold};
use crate::issue::{self, Issue, NamedIssue};
use crate::pattern::PathPattern;
use crate::project::{Project, ProjectName, Registry};
#[cfg(doc)]
use crate::protocol::Request;
use crate::queue::Priority;
use crate::status::TaskReport;
use crate::task::{Task, TaskId, TaskTitle};
use crate::transition::Trigger;
use crate::{Error, dependency};

/// One of the tasks that a client asks for with [`Request::RunAll`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlannedTask {
    /// What the others in the list call it. Nook does not keep it.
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

/// Why none of the tasks can be created. There can be several.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Mistake {
    /// The place in the list of the task that it is about, from 0.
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
}

/// What is known about a planned task once its fields are checked. What is wrong is missing.
struct Checked {
    agent: Option<String>,
    /// The name that the user gave.
    branch: Option<BranchName>,
    prompt: Option<String>,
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
    /// Creates `tasks`, all of them or none, and returns them in the same order without
    /// waiting for them, or every mistake in them. With `only_check`, nothing is recorded, and
    /// the tasks are returned as they would be before the first one starts.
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
    ) -> Result<Result<Vec<RequestedTask>, Vec<Mistake>>, Error> {
        self.blocking(move |this| this.request_all_now(&project, &tasks, only_check))
            .await
    }

    fn request_all_now(
        &self,
        project: &ProjectName,
        tasks: &[PlannedTask],
        only_check: bool,
    ) -> Result<Result<Vec<RequestedTask>, Vec<Mistake>>, Error> {
        if tasks.is_empty() {
            return Err(Error::other("there is no task to create"));
        }
        let read = load_project(&self.0.nook, project)?;
        let (registered, loaded) = &read;
        self.ensure_git(&loaded.config)?;
        let mut mistakes = Mistakes::default();
        let needs = needs(tasks, &mut mistakes);
        let mut checked = Vec::new();
        for (place, task) in tasks.iter().enumerate() {
            let agent = loaded.config.agent(task.agent.as_deref());
            let agent = agent.map(|agent| agent.name.clone());
            let agent = mistakes.take(place, Field::Agent, agent);
            checked.push(self.check(registered, agent, place, task, &mut mistakes));
        }
        let mut used = known_names(&registered.git_dir)?;
        let mut store = self.open_store(project)?;
        let short = self.measure(registered, &loaded.config);
        let mut running = self.running();
        let running = running.as_mut().ok_or_else(Error::daemon_stopping)?;
        // As for a single task, neither the project nor a name can be taken away from here on.
        Registry::load(&self.0.nook)?.find_by_name(project)?;
        let there = store.tasks()?;
        check_existing(tasks, &there, &mut mistakes);
        check_branches(&checked, &there, &used, &mut mistakes);
        if !mistakes.0.is_empty() {
            return Ok(Err(mistakes.0));
        }

        used.extend(names_of_tasks(&store)?);
        for branch in checked.iter().filter_map(|task| task.branch.as_ref()) {
            used.extend([branch.as_str().to_owned(), branch.dir_name()]);
        }
        let order = creation_order(&needs);
        let limits = running.limits(&loaded.config, &short);
        let created = store.create_all(only_check, |there, first| {
            let hold = hold::by_limits(&limits, there, None).unwrap_or(Hold::Others);
            let waits = format!("waiting {}", hold.why(&limits));
            let mut ids = vec![first; tasks.len()];
            for (id, &place) in (first.get()..).zip(&order) {
                ids[place] = TaskId::new(id).expect("it is not 0");
            }
            let create = |&place: &usize| {
                let (task, checked) = (&tasks[place], &checked[place]);
                let existing = task.after.iter().filter_map(|on| match on {
                    Needed::Task(id) => Some(*id),
                    Needed::Name(_) => None,
                });
                let new = needs[place].iter().map(|&on| ids[on]);
                let after: BTreeSet<_> = existing.chain(new).collect();
                let after: Vec<_> = after.into_iter().collect();
                // One of the new tasks has no state yet, so it is not done.
                let state_of = |id| there.get(&id).map(|task: &Task| task.state);
                let is_held = dependency::holders(&after, state_of).next().is_some();
                let (trigger, reason) = if is_held {
                    let reason = "a task that it needs is not done".to_owned();
                    (Trigger::RunWaiting, reason)
                } else {
                    (Trigger::RunAtLimit, waits.clone())
                };
                let issue = checked.issue.as_ref().map(|named| &named.issue);
                let branch = checked.branch.clone().unwrap_or_else(|| {
                    let branch = self.free_branch(project, ids[place], issue, &used);
                    used.extend([branch.as_str().to_owned(), branch.dir_name()]);
                    branch
                });
                let worktree = self.0.nook.task_worktree(project, &branch);
                let name = branch.as_str().to_owned();
                Ok(TaskCreated {
                    prompt: checked.prompt.clone(),
                    agent: checked.agent.clone(),
                    scope: task.scope.clone(),
                    issue: issue.cloned(),
                    title: task.title.clone(),
                    after,
                    priority: task.priority,
                    ..TaskCreated::new(trigger, name, worktree, reason)?
                })
            };
            order.iter().map(create).collect()
        })?;

        let mut requested: Vec<_> = order.into_iter().zip(created).collect();
        requested.sort_unstable_by_key(|&(place, _)| place);
        let report = |(place, mut task): (usize, Task)| {
            if !only_check {
                let read = (&read, &short);
                task = self.start_requested(running, &mut store, project, read, task);
            }
            let issue: &Option<NamedIssue> = &checked[place].issue;
            RequestedTask {
                title: task.title(),
                task: task.into(),
                is_issue_closed: issue.as_ref().is_some_and(|issue| issue.is_closed),
            }
        };
        Ok(Ok(requested.into_iter().map(report).collect()))
    }

    /// Checks what does not depend on the other tasks, and reads the issue. `agent` is the
    /// agent of the task, if there is one.
    fn check(
        &self,
        Project { git_dir, .. }: &Project,
        agent: Option<String>,
        place: usize,
        task: &PlannedTask,
        mistakes: &mut Mistakes,
    ) -> Checked {
        let branch = { task.branch.as_ref() }.and_then(|name| {
            let parsed = BranchName::parse(git_dir, name);
            mistakes.take(place, Field::Branch, parsed)
        });
        let issue = task.issue.and_then(|number| {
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
        let prompt = match &issue {
            Some(named) => Some(named.issue.text_with(written)),
            None => task.prompt.clone(),
        };
        Checked {
            agent,
            branch,
            prompt,
            issue,
        }
    }
}

/// The places of the tasks in the list that each of `tasks` needs. Notes a name that two have
/// or none, and tasks that would wait for each other.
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
    note_circles(tasks, &needs, mistakes);
    needs
}

/// Notes each circle once, at the first task in it.
fn note_circles(tasks: &[PlannedTask], needs: &[Vec<usize>], mistakes: &mut Mistakes) {
    let mut seen = BTreeSet::new();
    for place in 0..tasks.len() {
        if seen.contains(&place) {
            continue;
        }
        let Some(circle) = dependency::circle(place, &needs[place], |on| needs[on].clone()) else {
            continue;
        };
        let next = circle.get(1).unwrap_or(&place);
        let is_next = |on: &Needed| matches!(on, Needed::Name(name) if tasks[*next].name.as_ref() == Some(name));
        let index = tasks[place].after.iter().position(is_next);
        let names = { circle.iter().chain([&place]) }
            .map(|&place| format!("{:?}", tasks[place].name.as_deref().unwrap_or_default()));
        let message = format!(
            "the tasks would wait for each other in a circle: {}",
            names.collect::<Vec<_>>().join(" needs ")
        );
        mistakes.add(place, Field::After(index.unwrap_or_default()), message);
        seen.extend(circle);
    }
}

/// The places of the tasks in an order in which each one comes after all that it needs, and
/// otherwise as in the list. So no event names a task that is created only later.
fn creation_order(needs: &[Vec<usize>]) -> Vec<usize> {
    let mut order = Vec::new();
    let mut is_placed = vec![false; needs.len()];
    let next = |is_placed: &[bool]| {
        (0..needs.len())
            .find(|&place| !is_placed[place] && needs[place].iter().all(|&on| is_placed[on]))
    };
    while let Some(place) = next(&is_placed) {
        is_placed[place] = true;
        order.push(place);
    }
    order
}

/// Notes each number that no task in `there` has.
fn check_existing(tasks: &[PlannedTask], there: &[Task], mistakes: &mut Mistakes) {
    for (place, task) in tasks.iter().enumerate() {
        for (index, on) in task.after.iter().enumerate() {
            if let &Needed::Task(id) = on
                && !there.iter().any(|task| task.id == id)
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
fn check_branches(checked: &[Checked], there: &[Task], known: &[String], mistakes: &mut Mistakes) {
    let mut of_tasks: Vec<_> = { there.iter() }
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
mod tests {
    use super::creation_order;

    #[test]
    fn a_task_is_created_after_those_that_it_needs_and_otherwise_as_in_the_list() {
        let order = |needs: &[&[usize]]| {
            let needs: Vec<_> = needs.iter().map(|on| on.to_vec()).collect();
            creation_order(&needs)
        };
        assert_eq!(order(&[&[], &[0], &[]]), [0, 1, 2]);
        assert_eq!(order(&[&[2, 3], &[], &[3], &[]]), [1, 3, 2, 0]);
    }
}
