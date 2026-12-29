//! The plans that a lead has drafted: several tasks that belong together, as a
//! [file of tasks](crate::task_file). None of them exists before the person agrees.
//!
//! What a person was shown is what they agree to, so a draft never changes. Another one gets the next
//! number. That a plan was added is recorded nowhere but in its tasks, which are created in one step
//! with the ID of the call that drafted it. So nothing can say otherwise than they do.

use std::fs;
use std::io::ErrorKind;
use std::path::Path;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use super::protocol::PlanState;
use crate::Error;
use crate::event::ByLead;
use crate::private;
use crate::project::ProjectName;
use crate::task::{Task, TaskId};
use crate::task_file::TaskFile;

/// A plan as it is kept. Its number is its place in the file, from 1 on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Draft {
    /// The ID of the call with which the lead drafted it. The same one never makes a second plan.
    pub(crate) call: String,
    pub(crate) project: ProjectName,
    /// The file of tasks, as the lead wrote it.
    pub(crate) toml: String,
    /// Whether the person said no. They can still agree later.
    #[serde(default)]
    pub(crate) is_turned_down: bool,
}

impl Draft {
    /// How many tasks it has, in words.
    pub(crate) fn size(&self) -> String {
        match TaskFile::parse(&self.toml).tasks.len() {
            1 => "1 task".to_owned(),
            count => format!("{count} tasks"),
        }
    }
}

/// The drafts in `file`, or the [lists](super::suggest) that are kept in the same way, the first one
/// first. There are none if it is not there.
///
/// # Errors
///
/// Fails if it cannot be read or understood. Then nobody may go on as if there was none.
pub(crate) fn read<T: DeserializeOwned>(file: &Path) -> Result<Vec<T>, Error> {
    let what = || {
        format!(
            "could not read {}, which has what the lead drafted",
            file.display()
        )
    };
    match fs::read(file) {
        Ok(text) => serde_json::from_slice(&text).map_err(|error| Error::failed(what(), error)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => Err(Error::failed(what(), error)),
    }
}

/// Writes the `drafts` to `file`, so that whoever reads it finds all of them or all of the last ones.
pub(crate) fn write<T: Serialize>(file: &Path, drafts: &[T]) -> Result<(), Error> {
    let text = serde_json::to_vec(drafts).expect("names and texts are valid JSON");
    private::create_parent(file)
        .and_then(|()| private::replace(file, &text))
        .map_err(|error| Error::failed(format!("could not write {}", file.display()), error))
}

/// The `drafts` with their numbers.
pub(crate) fn all(drafts: &[Draft]) -> impl Iterator<Item = (u32, &Draft)> {
    (1..).zip(drafts)
}

/// The draft with this `number`, if there is one.
pub(crate) fn numbered(drafts: &[Draft], number: u32) -> Option<&Draft> {
    let found = all(drafts).find(|(it, _)| *it == number);
    found.map(|(_, draft)| draft)
}

/// The number of the last draft for the same project as that with this `number`, if that is a later one.
/// It takes the place of all before it, so that no plan is added in two versions.
pub(crate) fn replaced_by(drafts: &[Draft], number: u32) -> Option<u32> {
    let project = &numbered(drafts, number)?.project;
    let of_it = all(drafts).filter(|(_, draft)| draft.project == *project);
    let last = of_it.map(|(it, _)| it).last();
    last.filter(|last| *last != number)
}

/// How the plan with this `number` stands, if these are the tasks that were `made` of it.
pub(crate) fn state(drafts: &[Draft], number: u32, made: Vec<TaskId>) -> PlanState {
    if !made.is_empty() {
        return PlanState::Added { tasks: made };
    }
    if let Some(by) = replaced_by(drafts, number) {
        return PlanState::Replaced { by };
    }
    match numbered(drafts, number) {
        Some(draft) if draft.is_turned_down => PlanState::TurnedDown,
        _ => PlanState::Open,
    }
}

/// Those of the `tasks` that were made with the same call of the same lead as `by_lead`.
pub(crate) fn made_by<'a>(
    tasks: impl IntoIterator<Item = &'a Task>,
    by_lead: &ByLead,
) -> Vec<TaskId> {
    let is_it = |it: &ByLead| {
        it.lead == by_lead.lead
            && it.conversation == by_lead.conversation
            && it.call == by_lead.call
    };
    let of_it = tasks
        .into_iter()
        .filter(|task| task.by_lead.as_deref().is_some_and(is_it));
    of_it.map(|task| task.id).collect()
}

#[cfg(test)]
mod tests;
