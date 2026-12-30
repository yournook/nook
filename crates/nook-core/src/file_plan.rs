//! What is different in a file of tasks that was given before.
//!
//! Each task from a file has the path of the file and its entry recorded, and only that says that
//! it belongs there. The entry of a task is the one with the same name. Without a name, it is one
//! that has not changed at all, because nothing else tells which one it is.
//!
//! An entry is compared with what the file said before, and not with the task. So what a person
//! changed about the task by hand stays, unless the file says something new about it. The
//! difference shows what the task has now, because that is what gets lost.

pub(crate) mod event;

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::scheduler::{Needed, PlannedTask};
use crate::task::{Task, TaskId};

/// The file that a client has the tasks of a request from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GivenFile {
    /// Its path from the root of the repository, by which it is found again.
    pub path: String,
    /// Creates every task again, also if the file was given before. The earlier tasks stay as
    /// they are, and the file does not change them anymore.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub again: bool,
    /// Whether the file has a mistake because of which nobody knows the task of an entry, see
    /// [`TaskFile::is_unclear`](crate::task_file::TaskFile::is_unclear). A task can look as if its
    /// entry was gone then, so nothing is said about those that wait for it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub is_unclear: bool,
    /// The difference that the user agreed to. Nothing is changed if it is another one by now.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seen: Option<Vec<Step>>,
}

impl GivenFile {
    /// Whether the user agreed to a difference that drops tasks.
    pub(crate) fn drops(&self) -> bool {
        let mut steps = self.seen.iter().flatten();
        steps.any(|step| step.what == What::Drop)
    }
}

/// Where a task comes from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FromFile {
    /// As in [`GivenFile`].
    pub path: String,
    /// How often all tasks of the file had been created then, counted from 1. Only those of the
    /// last time belong to it.
    pub round: u32,
    /// What the file said about the task last.
    pub entry: PlannedTask,
}

/// How a person finds the entry of a task.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlaceInFile {
    /// As in [`GivenFile`].
    pub path: String,
    /// The name in the file.
    pub name: Option<String>,
}

impl From<FromFile> for PlaceInFile {
    fn from(from: FromFile) -> Self {
        Self {
            path: from.path,
            name: from.entry.name,
        }
    }
}

/// What a file means for one task.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Step {
    pub what: What,
    /// `None` for one that is created.
    pub task: Option<TaskId>,
    /// The name in the file.
    pub name: Option<String>,
    pub title: String,
    /// What the file says about it that it did not say before. Empty for a task that is created,
    /// and for one that the file does not have anymore.
    pub fields: Vec<FieldChange>,
}

/// What happens to the task of a [`Step`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum What {
    Create,
    Change,
    /// The file does not have it anymore.
    Drop,
    /// A run of it has begun, or it was dropped and retried, so it stays as it is.
    KeepStarted,
    /// It was closed, so it stays as it is.
    KeepClosed,
}

/// A key of an entry whose value is another one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FieldChange {
    pub key: Key,
    /// What the task has now, if a person can change that by hand, and otherwise what the file
    /// said before. `None` if there was nothing.
    pub from: Option<String>,
    /// What the file says now.
    pub to: Option<String>,
}

/// What an entry can say about a task, besides its name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, strum::Display)]
#[serde(rename_all = "snake_case")]
#[strum(serialize_all = "snake_case")]
pub enum Key {
    Prompt,
    Issue,
    After,
    Priority,
    Agent,
    Scope,
    Branch,
    Title,
}

impl Step {
    fn new(what: What, task: Option<&Task>, entry: &PlannedTask, fields: Vec<FieldChange>) -> Self {
        Self {
            what,
            task: task.map(|task| task.id),
            name: entry.name.clone(),
            title: task.map_or_else(|| title_of(entry), Task::title),
            fields,
        }
    }

    /// Whether the task gets what the entry says under one of `keys`, because it is created or
    /// because that has changed.
    pub(crate) fn sets(&self, keys: &[Key]) -> bool {
        match self.what {
            What::Create => true,
            What::Change => self.fields.iter().any(|field| keys.contains(&field.key)),
            What::Drop | What::KeepStarted | What::KeepClosed => false,
        }
    }

    /// Whether the task stays as it is, whatever the entry says.
    pub(crate) fn keeps(&self) -> bool {
        matches!(self.what, What::KeepStarted | What::KeepClosed)
    }

    /// Whether the branch of the task gets a new name because of `entry`. If the file names none,
    /// the name comes from the issue.
    pub(crate) fn names_branch(&self, entry: &PlannedTask) -> bool {
        self.sets(&[Key::Branch]) || (entry.branch.is_none() && self.sets(&[Key::Issue]))
    }
}

/// What the entries of a file mean for the tasks that there are.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FilePlan {
    /// The [round](FromFile::round) of the tasks that are created.
    pub(crate) round: u32,
    /// Whether every task is created, because there are none from the file yet, or because the
    /// user wants them again.
    pub(crate) is_new: bool,
    /// The task of each entry, if it has one, and what is done, if anything is different.
    pub(crate) entries: Vec<(Option<TaskId>, Option<Step>)>,
    /// The tasks whose entry is gone.
    pub(crate) gone: Vec<Step>,
}

impl FilePlan {
    /// Compares the `entries` of `file` with the tasks `there`. Everything that is compared is in
    /// those, so it is all from the same moment. Without a file, all are created.
    pub(crate) fn of<'a>(
        file: Option<&GivenFile>,
        entries: &[PlannedTask],
        there: impl IntoIterator<Item = &'a Task>,
    ) -> Self {
        let from_it = there.into_iter().filter_map(|task| {
            let from = task.from_file.as_deref()?;
            (from.path == file?.path).then_some((task, from))
        });
        let mut known: Vec<_> = from_it.collect();
        let last = known.iter().map(|(_, from)| from.round).max();
        let again = file.is_some_and(|file| file.again);
        known.retain(|(_, from)| !again && Some(from.round) == last);
        let names = known.iter();
        let names = names.filter_map(|(task, from)| Some((task.id, from.entry.name.clone()?)));
        let names: HashMap<_, _> = names.collect();
        let mut plan = Self {
            round: last.map_or(1, |last| last + u32::from(again)),
            is_new: known.is_empty(),
            entries: Vec::new(),
            gone: Vec::new(),
        };
        for entry in entries {
            let is_it = |(_, from): &(&Task, &FromFile)| {
                from.entry.name == entry.name && (entry.name.is_some() || from.entry == *entry)
            };
            let Some(place) = known.iter().position(is_it) else {
                let step = Step::new(What::Create, None, entry, Vec::new());
                plan.entries.push((None, Some(step)));
                continue;
            };
            let (task, from) = known.remove(place);
            let fields = changed(task, &from.entry, entry, &names);
            let what = if task.never_ran() {
                What::Change
            } else if task.state.is_closed() {
                What::KeepClosed
            } else {
                What::KeepStarted
            };
            let step = Step::new(what, Some(task), entry, fields);
            let is_different = !step.fields.is_empty();
            plan.entries
                .push((Some(task.id), is_different.then_some(step)));
        }
        // Nobody has to know of one that is over.
        known.retain(|(task, _)| !task.state.is_closed());
        let gone = known.into_iter().map(|(task, from)| {
            let what = if task.never_ran() {
                What::Drop
            } else {
                What::KeepStarted
            };
            Step::new(what, Some(task), &from.entry, Vec::new())
        });
        plan.gone = gone.collect();
        plan
    }

    /// Whether the task `id` gives up the name of its branch, because it is dropped or gets
    /// another name. `entries` are those of the file.
    pub(crate) fn frees_branch(&self, id: TaskId, entries: &[PlannedTask]) -> bool {
        let mut steps = self.entries.iter().zip(entries);
        steps.any(|((task, step), entry)| {
            *task == Some(id) && step.as_ref().is_some_and(|step| step.names_branch(entry))
        }) || { self.gone.iter() }.any(|step| step.task == Some(id) && step.what == What::Drop)
    }

    /// Everything that is different, in the order of the file.
    pub(crate) fn steps(&self) -> Vec<Step> {
        let entries = self.entries.iter().filter_map(|(_, step)| step.as_ref());
        entries.chain(&self.gone).cloned().collect()
    }
}

/// What the task of `entry` will be about, as far as the file alone says it.
fn title_of(entry: &PlannedTask) -> String {
    if let Some(title) = &entry.title {
        return title.as_str().to_owned();
    }
    let mut lines = entry.prompt.iter().flat_map(|prompt| prompt.lines());
    let first = lines.find(|line| !line.trim().is_empty());
    let issue = || format!("issue #{}", entry.issue.unwrap_or_default());
    first.map_or_else(issue, |line| line.trim().to_owned())
}

/// What the entry `new` of `task` says otherwise than the `old` one. `names` are those of the tasks
/// of the file.
fn changed(
    task: &Task,
    old: &PlannedTask,
    new: &PlannedTask,
    names: &HashMap<TaskId, String>,
) -> Vec<FieldChange> {
    // Without `..`, so that whoever adds a field has to say here what its change means.
    let PlannedTask {
        // It says which task this is.
        name: _,
        prompt,
        issue,
        // Only the terminal UI sends it.
        read: _,
        after,
        branch,
        agent,
        scope,
        title,
        priority,
    } = new;
    let issue_text = |issue: Option<u64>| issue.map(|number| format!("#{number}"));
    let title_text = |title: &Option<_>| title.clone().map(String::from);
    // What a person wrote is all that the task is asked, also instead of the text of the issue. It
    // is lost with another issue too, because the agent would not hear of that otherwise.
    let is_prompt_same = old.prompt == *prompt && (old.issue == *issue || !task.has_own_prompt);
    let asked = if task.has_own_prompt {
        &task.prompt
    } else {
        &old.prompt
    };
    let waits_for = task.after.iter().map(|on| match names.get(on) {
        Some(name) => Needed::Name(name.clone()),
        None => Needed::Task(*on),
    });
    let mut changes = Vec::new();
    let mut compare = |key, is_same: bool, from: Option<String>, to: Option<String>| {
        if !is_same {
            changes.push(FieldChange { key, from, to });
        }
    };
    compare(Key::Prompt, is_prompt_same, asked.clone(), prompt.clone());
    compare(
        Key::Issue,
        old.issue == *issue,
        issue_text(old.issue),
        issue_text(*issue),
    );
    compare(
        Key::After,
        old.after == *after,
        listed(waits_for),
        listed(after),
    );
    compare(
        Key::Priority,
        old.priority == *priority,
        Some(task.priority.to_string()),
        Some(priority.to_string()),
    );
    compare(
        Key::Agent,
        old.agent == *agent,
        task.agent.clone(),
        agent.clone(),
    );
    compare(
        Key::Scope,
        old.scope == *scope,
        listed(&old.scope),
        listed(scope),
    );
    compare(
        Key::Branch,
        old.branch == *branch,
        old.branch.clone(),
        branch.clone(),
    );
    compare(
        Key::Title,
        old.title == *title,
        title_text(&old.title),
        title_text(title),
    );
    changes
}

/// `items` with commas between them, or `None` if there are none.
fn listed(items: impl IntoIterator<Item: ToString>) -> Option<String> {
    let items: Vec<_> = items.into_iter().map(|item| item.to_string()).collect();
    (!items.is_empty()).then(|| items.join(", "))
}

#[cfg(test)]
mod tests;
