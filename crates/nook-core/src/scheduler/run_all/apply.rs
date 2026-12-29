//! What has to be recorded so that the tasks are as their file says, and what they would wait for
//! in vain then.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use super::{Checked, Field, Mistakes, Needed, PlannedTask, RequestedTask};
use crate::Error;
use crate::dependency::{self, circle, describe_circle, issue_of};
use crate::event::{ByLead, Event, Replanned, Rescheduled, StateChanged, TaskCreated};
use crate::file_plan::{FilePlan, FromFile, GivenFile, Key, Step, What};
use crate::issue::{Issue, NamedIssue};
use crate::project::ProjectName;
use crate::prompt::ensure_fits;
use crate::protocol::Response;
use crate::reach::Reach;
use crate::scheduler::Scheduler;
use crate::task::{Task, TaskId, TaskState};
use crate::transition::Trigger;

/// The tasks of a list, each with what is known about it. Each `Vec` has them in the same order.
pub(super) struct Apply<'a> {
    pub(super) scheduler: &'a Scheduler,
    pub(super) project: &'a ProjectName,
    pub(super) file: Option<&'a GivenFile>,
    pub(super) tasks: &'a [PlannedTask],
    pub(super) plan: &'a FilePlan,
    pub(super) checked: &'a [Checked],
    /// The lead that has drafted them, if one did.
    pub(super) by_lead: Option<&'a ByLead>,
    /// Whether that lead reads other projects too.
    pub(super) has_others: bool,
    /// What the agent of each reads beside its own project.
    pub(super) reaches: Vec<Option<Reach>>,
    /// The IDs that they have or get.
    pub(super) ids: Vec<TaskId>,
    /// All tasks of the project before anything is changed.
    pub(super) before: BTreeMap<TaskId, Task>,
    /// The names that no branch can get.
    pub(super) used: Vec<String>,
}

/// The places of the tasks to which `what` happens, each with that step.
fn steps_of(plan: &FilePlan, what: What) -> impl Iterator<Item = (usize, &Step)> {
    let entries = plan.entries.iter().enumerate();
    let steps = entries.filter_map(|(place, (_, step))| Some((place, step.as_ref()?)));
    steps.filter(move |(_, step)| step.what == what)
}

/// What the agent is asked: the text of the issue, if there is one, and then what the user wrote.
fn prompt_of(entry: &PlannedTask, issue: Option<&Issue>) -> Option<String> {
    let written = entry.prompt.as_deref();
    issue.map_or_else(|| entry.prompt.clone(), |it| Some(it.text_with(written)))
}

impl Apply<'_> {
    /// The tasks that are dropped, because the file does not have them anymore.
    pub(super) fn dropped(&self) -> impl Iterator<Item = &Task> {
        let dropped = self.plan.gone.iter().filter(|it| it.what == What::Drop);
        dropped.filter_map(|step| self.before.get(&step.task?))
    }

    /// Everything that has to be recorded. The new tasks are created in this `order`, and those
    /// that nothing else holds back are queued because of `waits`. No event names a task that is
    /// created only later.
    pub(super) fn events(
        &mut self,
        order: &[usize],
        waits: &str,
    ) -> Result<Vec<(TaskId, Event)>, Error> {
        let mut events = Vec::new();
        let path = self.file.map_or("", |file| &file.path);
        for task in self.dropped() {
            let replanned = Replanned::without_file(task);
            events.push((task.id, Event::Replanned(Box::new(replanned))));
            let reason = format!("dropped by the user, because {path} does not have it anymore");
            let change = StateChanged::new(task.state, Trigger::Drop, reason)?;
            events.push((task.id, Event::StateChanged(change)));
        }
        let mut rescheduled = Vec::new();
        for (place, step) in steps_of(self.plan, What::Change) {
            let id = self.ids[place];
            let (replanned, then) = self.change(place, step);
            events.push((id, Event::Replanned(Box::new(replanned))));
            rescheduled.push((id, Event::Rescheduled(then)));
        }
        for &place in order {
            let created = self.create(place, waits)?;
            events.push((self.ids[place], Event::TaskCreated(created)));
        }
        events.extend(rescheduled);
        Ok(events)
    }

    /// How the task at `place`, which has not started, is after `step`.
    fn change(&mut self, place: usize, step: &Step) -> (Replanned, Rescheduled) {
        let task = self.before[&self.ids[place]].clone();
        let (entry, checked) = (&self.tasks[place], &self.checked[place]);
        // The text of the same issue stays as it was, because nobody has seen another one.
        let issue = if step.sets(&[Key::Issue]) {
            checked.issue.as_ref().map(|named| named.issue.clone())
        } else {
            task.issue
        };
        let prompt = if step.sets(&[Key::Prompt, Key::Issue]) {
            prompt_of(entry, issue.as_ref())
        } else {
            task.prompt
        };
        let after = if step.sets(&[Key::After]) {
            self.after(place)
        } else {
            task.after
        };
        let sets_priority = step.sets(&[Key::Priority]);
        let rescheduled = Rescheduled {
            priority: if sets_priority {
                entry.priority
            } else {
                task.priority
            },
            after,
            sets_priority,
            agent: checked.agent.clone().filter(|_| step.sets(&[Key::Agent])),
        };
        let (branch, worktree) = if step.names_branch(entry) {
            self.branch(place, issue.as_ref())
        } else {
            (task.branch, task.worktree)
        };
        let replanned = Replanned {
            from_file: self.source_of(place),
            prompt,
            issue,
            title: entry.title.clone(),
            scope: entry.scope.clone(),
            branch,
            worktree,
        };
        (replanned, rescheduled)
    }

    fn create(&mut self, place: usize, waits: &str) -> Result<TaskCreated, Error> {
        let (task, checked) = (&self.tasks[place], &self.checked[place]);
        let after = self.after(place);
        // One of the new tasks has no state yet, so it is not done.
        let state_of = |id| self.before.get(&id).map(|task| task.state);
        let is_held = dependency::holders(&after, state_of).next().is_some();
        let (trigger, reason) = if is_held {
            let reason = "a task that it needs is not done".to_owned();
            (Trigger::RunWaiting, reason)
        } else {
            (Trigger::RunAtLimit, waits.to_owned())
        };
        let issue = checked.issue.as_ref().map(|named| &named.issue);
        let (branch, worktree) = self.branch(place, issue);
        Ok(TaskCreated {
            prompt: prompt_of(task, issue),
            agent: checked.agent.clone(),
            scope: task.scope.clone(),
            issue: issue.cloned(),
            title: task.title.clone(),
            after,
            priority: task.priority,
            from_file: self.source_of(place),
            by_lead: self.by_lead.map(|by| Box::new(by.of_issue(task.issue))),
            reach: self.reaches[place].clone(),
            ..TaskCreated::new(trigger, branch, worktree, reason)?
        })
    }

    fn source_of(&self, place: usize) -> Option<Box<FromFile>> {
        self.file.map(|file| {
            Box::new(FromFile {
                path: file.path.clone(),
                round: self.plan.round,
                entry: self.tasks[place].clone(),
            })
        })
    }

    /// A new name for the branch of the task at `place`, and its worktree: the one that the user
    /// gave, or a free one.
    fn branch(&mut self, place: usize, issue: Option<&Issue>) -> (String, PathBuf) {
        let given = self.checked[place].branch.clone();
        let branch = given.unwrap_or_else(|| {
            let (project, id) = (self.project, self.ids[place]);
            let branch = self.scheduler.free_branch(project, id, issue, &self.used);
            self.used
                .extend([branch.as_str().to_owned(), branch.dir_name()]);
            branch
        });
        let worktree = self.scheduler.0.nook.task_worktree(self.project, &branch);
        (branch.as_str().to_owned(), worktree)
    }

    /// Tells what became of the tasks. `task_of` gives each one as it is then.
    pub(super) fn answer(&self, task_of: impl Fn(TaskId) -> Task) -> Response {
        let report = |id: TaskId, issue: Option<&NamedIssue>| {
            let task = task_of(id);
            RequestedTask {
                title: task.title(),
                lacks_others: self.has_others && task.reach.is_none(),
                task: task.into(),
                is_issue_closed: issue.is_some_and(|issue| issue.is_closed),
            }
        };
        let all_of = |what| {
            let steps = steps_of(self.plan, what);
            steps.map(|(place, _)| report(self.ids[place], self.checked[place].issue.as_ref()))
        };
        let created = all_of(What::Create).collect();
        if self.plan.is_new {
            return Response::TasksRequested { tasks: created };
        }
        let dropped = self.dropped().map(|task| report(task.id, None));
        let changed = all_of(What::Change).chain(dropped).collect();
        Response::FileApplied { created, changed }
    }

    /// The tasks that the one at `place` waits for if it is as the list says, sorted by ID.
    fn after(&self, place: usize) -> Vec<TaskId> {
        let after = self.tasks[place].after.iter();
        let after: BTreeSet<_> = after.filter_map(|on| self.id_of(on)).collect();
        after.into_iter().collect()
    }

    fn id_of(&self, on: &Needed) -> Option<TaskId> {
        match on {
            Needed::Task(id) => Some(*id),
            Needed::Name(name) => {
                let mut tasks = self.tasks.iter();
                let place = tasks.position(|task| task.name.as_ref() == Some(name))?;
                Some(self.ids[place])
            }
        }
    }

    /// Notes each task that is asked more `then` than an agent can get.
    pub(super) fn check_prompts(&self, then: &BTreeMap<TaskId, Task>, mistakes: &mut Mistakes) {
        for (place, id) in self.ids.iter().enumerate() {
            let step = self.plan.entries[place].1.as_ref();
            if !step.is_some_and(|step| step.sets(&[Key::Prompt, Key::Issue])) {
                continue;
            }
            let asked = then.get(id).and_then(|task| task.prompt.as_deref());
            let field = match self.tasks[place].prompt {
                Some(_) => Field::Prompt,
                None => Field::Issue,
            };
            mistakes.take(place, field, ensure_fits([], asked.unwrap_or_default()));
        }
    }

    /// Notes each circle in which tasks of the list would wait for each other `then`, also if it
    /// goes through others. If the file was given before, also notes each task that would never
    /// start because of what the file changes, unless a mistake about a name hides which tasks
    /// it still has.
    pub(super) fn check_waits(&self, then: &BTreeMap<TaskId, Task>, mistakes: &mut Mistakes) {
        let is_unclear = self.file.is_some_and(|file| file.is_unclear)
            || mistakes.0.iter().any(|it| it.field == Field::Name);
        self.note_circles(then, mistakes);
        if !self.plan.is_new && !is_unclear {
            self.note_stuck(then, mistakes);
        }
    }

    /// Notes each circle once, at the first task in it.
    fn note_circles(&self, then: &BTreeMap<TaskId, Task>, mistakes: &mut Mistakes) {
        let needs_of = |id| then.get(&id).map_or_default(Task::needs);
        let name = |id| {
            let place = self.ids.iter().position(|&other| other == id);
            let name = place.and_then(|place| self.tasks[place].name.as_ref());
            name.map_or_else(|| format!("task {id}"), |name| format!("{name:?}"))
        };
        let mut seen = BTreeSet::new();
        for (place, &id) in self.ids.iter().enumerate() {
            if seen.contains(&id) {
                continue;
            }
            let Some(circle) = circle(id, &needs_of(id), needs_of) else {
                continue;
            };
            let next = *circle.get(1).unwrap_or(&id);
            let index = self.index_in_after(place, next);
            let message = format!(
                "the tasks would wait for each other in a circle: {}",
                describe_circle(&circle, name)
            );
            mistakes.add(place, index.map_or(Field::Name, Field::After), message);
            seen.extend(circle);
        }
    }

    fn index_in_after(&self, place: usize, on: TaskId) -> Option<usize> {
        let mut after = self.tasks[place].after.iter();
        after.position(|other| self.id_of(other) == Some(on))
    }

    /// Notes each task that would wait `then` for one that was given up, or for one that is stuck
    /// behind such a one, if it does not do so already.
    fn note_stuck(&self, then: &BTreeMap<TaskId, Task>, mistakes: &mut Mistakes) {
        let is_given_up = |tasks: &BTreeMap<TaskId, Task>, id: TaskId| {
            let task = tasks.get(&id);
            task.is_some_and(|it| matches!(it.state, TaskState::Dropped | TaskState::Cleaned))
        };
        for task in then.values().filter(|it| it.state == TaskState::Waiting) {
            let id = task.id;
            let had = self.before.get(&id).map_or_default(Task::needs);
            for on in task.needs() {
                let Some(other) = then.get(&on) else { continue };
                let (was, is) = (is_given_up(&self.before, on), is_given_up(then, on));
                // Whoever waited for one that gets stuck now hears that from that one.
                if had.contains(&on) && (was || !is) {
                    continue;
                }
                let why = if is && !was {
                    "is dropped because the file does not have it anymore".to_owned()
                } else if is {
                    format!("is {}", other.state)
                } else if !other.stuck_behind().is_empty() {
                    "is stuck itself behind another one".to_owned()
                } else {
                    continue;
                };
                let place = self.ids.iter().position(|&other| other == id);
                let index = place.and_then(|place| self.index_in_after(place, on));
                // The file does not change what a task that has started waits for.
                let field = index.filter(|_| task.never_ran()).map(Field::After);
                let who = match place {
                    Some(_) => "this task".to_owned(),
                    None => format!("task {id}, which is not from this file,"),
                };
                let what_to_do = match (field, issue_of(on, &task.blocked_by)) {
                    (_, Some(issue)) => {
                        format!(
                            "it does so because {issue} blocks its issue, so remove that on GitHub first"
                        )
                    }
                    (Some(_), None) => "take it out of `after`".to_owned(),
                    (None, None) => format!("run `nook task change {id} --not-after {on}` first"),
                };
                // One that is not in the list has no line.
                mistakes.add(
                    place.unwrap_or(self.tasks.len()),
                    field.unwrap_or(Field::Name),
                    format!(
                        "{who} would never start, because it waits for task {on}, which {why}; \
                         {what_to_do}"
                    ),
                );
            }
        }
    }
}
