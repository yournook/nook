//! A new task is made once, also if the answer to it gets lost.

use nook_protocol::scheduler::{NewTask, Work};
use nook_protocol::status::TaskReport;
use nook_protocol::task::TaskId;
use nook_words::say;
use serde::{Deserialize, Serialize};

use crate::Machine;
use crate::ask::{Answer, Failure};
use crate::dialog::created;
use crate::snapshot::ProjectKey;

/// A task that was sent and not answered. An app keeps it until [`Machine::make_task`] says
/// otherwise, if it can also past its own end.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Sent {
    project: ProjectKey,
    prompt: String,
    /// The newest task of the project before.
    last: Option<TaskId>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Made {
    pub task: TaskReport,
    /// By an earlier try, whose answer got lost. The app opens it, so that the person sees that it
    /// is the one that they mean.
    pub was_there: bool,
}

impl Made {
    #[must_use]
    pub fn says(&self) -> String {
        if self.was_there {
            say!("Task {id} was made already.", id = self.task.id)
        } else {
            created(&self.task)
        }
    }
}

impl Machine {
    /// Makes the task. If it is the one that was `sent` before, it first looks whether it is there.
    /// `keep` gets what to keep: before the task is sent, and again once its answer is there.
    pub fn make_task(
        &self,
        new: NewTask,
        sent: Option<Sent>,
        keep: impl Fn(Option<Sent>),
    ) -> Answer<Made> {
        let made = |task, was_there| {
            keep(None);
            Ok(Made { task, was_there })
        };
        let (Work::Prompt(prompt) | Work::Conversation(Some(prompt))) = &new.work else {
            // Nothing tells it from another one.
            return made(self.new_task(new)?, false);
        };
        let prompt = prompt.clone();
        let project = ProjectKey {
            machine: self.id(),
            project: new.project.clone(),
        };
        let last = match sent.filter(|it| it.project == project && it.prompt == prompt) {
            Some(sent) => {
                if let Some(task) = self.made_since(&project, sent.last, &prompt)? {
                    return made(task, true);
                }
                sent.last
            }
            None => self.last_task(&project)?,
        };
        keep(Some(Sent {
            project: project.clone(),
            prompt: prompt.clone(),
            last,
        }));
        let failure = match self.new_task(new) {
            Ok(task) => return made(task, false),
            Err(failure) => failure,
        };
        if failure.is_refusal() {
            keep(None);
            return Err(failure);
        }
        if let Ok(Some(task)) = self.made_since(&project, last, &prompt) {
            return made(task, true);
        }
        let says = failure.says().trim_end_matches('.');
        Err(Failure::new(say!(
            "{says}. Start it again. If the task is there already, nook opens it.",
            says
        )))
    }

    /// The newest task of the project.
    fn last_task(&self, key: &ProjectKey) -> Answer<Option<TaskId>> {
        Ok(self.tasks(key)?.iter().map(|task| task.id).max())
    }

    fn made_since(
        &self,
        key: &ProjectKey,
        last: Option<TaskId>,
        prompt: &str,
    ) -> Answer<Option<TaskReport>> {
        let tasks = self.tasks(key)?.into_iter();
        for task in tasks.filter(|task| Some(task.id) > last) {
            let details = self.details(&key.task(task.id))?;
            let asked = details.asked.first().map(|part| part.text.trim());
            if asked == Some(prompt.trim()) {
                return Ok(Some(task));
            }
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests;
