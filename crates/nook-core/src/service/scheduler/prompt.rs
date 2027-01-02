//! See [`crate::records::prompt`].

use super::Scheduler;
use crate::Error;
use crate::records::config::load_project;
use crate::records::prompt::{NewPrompt, PromptEdit};
use crate::records::task::{Seen, Task};
use crate::repository::project::{ProjectName, Registry};

impl Scheduler {
    /// Nothing starts, and the place of the task in the queue stays.
    pub(crate) async fn edit_prompt(
        &self,
        project: ProjectName,
        seen: impl Into<Seen>,
        new: NewPrompt,
    ) -> Result<Task, Error> {
        let seen = seen.into();
        let id = seen.task;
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
            // One after the other, or two texts that fit only alone would both be taken.
            let _running = this.running();
            store.edit_prompt(seen, &new, this.is_for_a_lead())
        })
        .await
    }
}
