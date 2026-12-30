//! Comparing a file of tasks with what was given before. What a difference is, is in
//! `nook-protocol`.

use std::collections::HashMap;

use crate::records::task::{Task, TaskId};
use crate::service::scheduler::{Needed, PlannedTask};

pub use nook_protocol::file_plan::*;

pub mod event;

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
