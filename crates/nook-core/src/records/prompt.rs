//! The parts of the text that an agent gets, and the prompt of a task in the event store.

use nook_protocol::event::Event;
use nook_protocol::requests::Requests;

use crate::Error;
use crate::records::config::{Agent, PROMPT};
use crate::records::store::EventStore;
use crate::records::task::history::History;
use crate::records::task::{Task, TaskId};

pub use nook_protocol::prompt::*;

pub(crate) mod parts;

/// How long everything that the user asked for can be, in bytes. The agent gets it as one argument
/// of its program, and `ARGUMENT` is what Linux allows for one. The rest is for what Nook and the
/// settings of the agent put around it.
pub const LONGEST_TEXT: usize = 120 * 1024;

/// How many texts the user can write before the headings that they get count too. So many
/// headings are in the rest.
const FREE_HEADINGS: usize = 16;

/// How many bytes such a heading has at most.
const HEADING: usize = 48;

impl EventStore {
    /// Changes what the task `id` is asked, or adds to what its next automatic retry is told, as
    /// [`Task::prompt_edit`] says. Returns the task as it is then. Its place in the queue and the
    /// time of the retry stay.
    ///
    /// # Errors
    ///
    /// Fails, and changes nothing, if the task has started or waits for no automatic retry, if it
    /// is not as the person saw it, if the text leaves the agent with nothing, if it is too long
    /// for an agent, and as [`EventStore::events`] does.
    pub(crate) fn edit_prompt(&mut self, id: TaskId, new: &NewPrompt) -> Result<Task, Error> {
        let history = self.history(id)?;
        self.record_checked(id, |task| {
            let event = task.take_prompt(new)?;
            match &event {
                Some(Event::PromptAdded(_)) => history.ensure_all_fits(&new.text)?,
                Some(_) => ensure_fits([], &new.text)?,
                None => {}
            }
            Ok(event)
        })
    }
}

impl History {
    /// Refuses the text `new` for another run if an agent in a new conversation could not get it
    /// after everything that was asked before. One that only repeats the first or the last text
    /// adds nothing.
    pub(crate) fn ensure_fits(&self, new: &str) -> Result<(), Error> {
        if Requests::of(&self.asked).is_new(new) {
            ensure_fits(self.asked.iter().map(|part| part.text.as_str()), new)?;
        }
        Ok(())
    }

    /// Like [`Self::ensure_fits`] for an agent that is told everything, so also what came after
    /// the first text if `new` repeats that.
    pub(crate) fn ensure_all_fits(&self, new: &str) -> Result<(), Error> {
        if self.asked.last().is_some_and(|last| last.text == new) {
            return Ok(());
        }
        ensure_fits(self.asked.iter().map(|part| part.text.as_str()), new)
    }

    /// Refuses `agent` for a run in which it works alone if the task was created to talk and it
    /// would be told nothing: until now, it may have run only with its `interactive_args`.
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

/// Refuses `new` if an agent cannot get it after the `earlier` texts.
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
