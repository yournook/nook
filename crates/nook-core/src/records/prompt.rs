//! The parts of the text that an agent gets.

use nook_protocol::event::{Event, Origin};
use nook_protocol::requests::Requests;

use crate::Error;
use crate::records::config::{Agent, PROMPT};
use crate::records::store::EventStore;
use crate::records::task::history::History;
use crate::records::task::{Seen, Task};

pub use nook_protocol::prompt::*;

pub(crate) mod parts;

/// How many bytes everything has that the user asked for. The agent gets it as one argument, and
/// `ARGUMENT` is what Linux allows for one. The rest is for what Nook and the settings of the agent
/// put around it.
pub const LONGEST_TEXT: usize = 120 * 1024;

/// The user can write so many texts before the headings that they get count too.
const FREE_HEADINGS: usize = 16;

const HEADING: usize = 48;

impl EventStore {
    /// Adds to what the next automatic retry is told instead, if [`Task::prompt_edit`] says so. The
    /// place of the task in the queue and the time of the retry stay. A text that is `by_a_lead`
    /// keeps Nook from merging the task by itself.
    pub(crate) fn edit_prompt(
        &mut self,
        seen: impl Into<Seen>,
        new: &NewPrompt,
        by_a_lead: bool,
    ) -> Result<Task, Error> {
        let seen = seen.into();
        let id = seen.task;
        let history = self.history(id)?;
        self.record_all_checked(id, |task| {
            seen.ensure_still(task)?;
            let Some(event) = task.take_prompt(new)? else {
                return Ok(Vec::new());
            };
            match &event {
                Event::PromptAdded(_) => history.ensure_all_fits(&new.text)?,
                _ => ensure_fits([], &new.text)?,
            }
            let hold = task.hold_merge_because(Origin::Lead).filter(|_| by_a_lead);
            let hold = hold.map(Event::MergeHeld);
            Ok([event].into_iter().chain(hold).collect())
        })
    }
}

impl History {
    /// Refuses `new` if an agent in a new conversation could not get it after everything that was
    /// asked before. One that only repeats the first or the last text adds nothing.
    pub(crate) fn ensure_fits(&self, new: &str) -> Result<(), Error> {
        if Requests::of(&self.asked).is_new(new) {
            ensure_fits(self.asked.iter().map(|part| part.text.as_str()), new)?;
        }
        Ok(())
    }

    /// An agent that is told everything also gets what came after the first text if `new` repeats
    /// that.
    pub(crate) fn ensure_all_fits(&self, new: &str) -> Result<(), Error> {
        if self.asked.last().is_some_and(|last| last.text == new) {
            return Ok(());
        }
        ensure_fits(self.asked.iter().map(|part| part.text.as_str()), new)
    }

    /// Refuses `agent` if it would be told nothing: until now, the task may have run only with its
    /// `interactive_args`.
    pub(crate) fn ensure_told_alone(&self, agent: &Agent) -> Result<(), Error> {
        if self.was_created_to_talk() && !agent.args.iter().any(|arg| arg.contains(PROMPT)) {
            return Err(Error::other(format!(
                "the agent {:?} does not get a prompt when it works alone: add \"{{prompt}}\" to \
                 its `args` in {}",
                agent.name, agent.file
            )));
        }
        Ok(())
    }
}

/// An agent gets `new` after the `earlier` texts.
pub(crate) fn ensure_fits<'a>(
    earlier: impl IntoIterator<Item = &'a str>,
    new: &str,
) -> Result<(), Error> {
    let earlier: Vec<usize> = earlier.into_iter().map(str::len).collect();
    let headings = earlier.len().saturating_sub(FREE_HEADINGS) * HEADING;
    let earlier = earlier.iter().sum::<usize>() + headings;
    if earlier + new.len() <= LONGEST_TEXT {
        return Ok(());
    }
    let kib = |bytes: usize| bytes.div_ceil(1024);
    let before = if earlier == 0 {
        String::new()
    } else {
        format!(", and what you asked for before has {} KiB", kib(earlier))
    };
    Err(Error::other(format!(
        "the text is too long: it has {} KiB{before}, and an agent can get {} KiB; put it in a \
         file of the repository and name that",
        kib(new.len()),
        kib(LONGEST_TEXT)
    )))
}

#[cfg(test)]
mod tests;
