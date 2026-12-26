//! Changing what a task is asked before it starts, and adding to its next automatic retry, see
//! [`crate::prompt`].

use super::Scheduler;
use crate::Error;
use crate::config::load_project;
use crate::project::{ProjectName, Registry};
use crate::prompt::{NewPrompt, PromptEdit};
use crate::task::{Task, TaskId};

impl Scheduler {
    /// Takes in what a person wrote for a task that no agent works on yet. Returns the task as it
    /// was changed. Nothing starts, and the place of the task in the queue stays.
    ///
    /// # Errors
    ///
    /// Fails if there is no such project, if the task is a conversation whose agent gets no
    /// prompt, and as [`EventStore::edit_prompt`](crate::store::EventStore::edit_prompt) does.
    pub(crate) async fn edit_prompt(
        &self,
        project: ProjectName,
        id: TaskId,
        new: NewPrompt,
    ) -> Result<Task, Error> {
        self.blocking(move |this| {
            Registry::load(&this.0.nook)?.find_by_name(&project)?;
            let mut store = this.open_store(&project)?;
            let task = store.task(id)?;
            // An automatic retry works alone, also after a conversation.
            let will_talk = task.interactive && task.prompt_edit() == Some(PromptEdit::Change);
            if will_talk && !new.text.trim().is_empty() {
                let history = store.history(id)?;
                let (_, loaded) = load_project(&this.0.nook, &project)?;
                loaded
                    .config
                    .agent(history.agent())?
                    .check_interactive(true)?;
            }
            let mut task = {
                // One after the other, or two texts that fit only alone would both be taken.
                let _running = this.running();
                store.edit_prompt(id, &new)?
            };
            this.tell_why_now(&project, [(id, task.state, &mut task.reason)]);
            Ok(task)
        })
        .await
    }
}
