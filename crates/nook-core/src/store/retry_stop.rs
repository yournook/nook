//! What the event store decides about a stop of the automatic retries, see
//! [`crate::retry_stop`].

use super::EventStore;
use crate::Error;
use crate::event::{Event, PromptAdded, Rescheduled, RetriesAllowed, RetryTakenOver};
use crate::prompt::ensure_fits;
use crate::requests::Requests;
use crate::retry_stop::RetryStop;
use crate::task::history::History;
use crate::task::{Task, TaskId};

impl EventStore {
    /// Why the automatic retries of the project are stopped, or `None` if they are not.
    ///
    /// # Errors
    ///
    /// Returns [`Error::EventStore`] if SQLite fails.
    pub fn retry_stop(&self) -> Result<Option<RetryStop>, Error> {
        Ok(self.folded()?.streak.stop())
    }

    /// Whether the task `id` waits in the queue for an automatic retry that the stop holds back.
    pub(crate) fn holds_retry(&self, id: TaskId) -> Result<bool, Error> {
        let folded = self.folded()?;
        Ok(folded.is_held_retry(folded.task(id)?))
    }

    /// Allows the automatic retries of the project again, if they are stopped. Only for a person
    /// who asks for it.
    pub(crate) fn allow_retries(&mut self) -> Result<(), Error> {
        self.append(|tasks| {
            let allowed = |stop: RetryStop| {
                let event = Event::RetriesAllowed(RetriesAllowed {});
                (stop.task, vec![event])
            };
            Ok(tasks.streak.stop().map(allowed))
        })?;
        Ok(())
    }

    /// Makes the automatic retry for which the task `id` waits in the queue a run that a person
    /// asked for, with `prompt` as another text for its agent and in `agent` if they gave them.
    /// Does nothing and returns `None` unless the stop of the automatic retries holds it back.
    ///
    /// # Errors
    ///
    /// Fails if the text is empty or too long for an agent, and as [`EventStore::history`] does.
    pub(crate) fn take_over_retry(
        &mut self,
        id: TaskId,
        prompt: Option<&str>,
        agent: Option<&str>,
    ) -> Result<Option<Task>, Error> {
        let history = self.history(id)?;
        self.append(|tasks| {
            let task = tasks.task(id)?;
            if !tasks.is_held_retry(task) {
                return Ok(None);
            }
            let mut events = Vec::new();
            events.extend(added(&history, prompt)?);
            events.extend(agent.map(|agent| {
                Event::Rescheduled(Rescheduled {
                    priority: task.priority,
                    after: task.after.clone(),
                    sets_priority: false,
                    agent: Some(agent.to_owned()),
                })
            }));
            events.push(Event::RetryTakenOver(RetryTakenOver {}));
            Ok(Some((id, events)))
        })
    }
}

/// What is recorded if the person wrote `prompt` for the run, unless they only repeat what the
/// agent is told anyway.
fn added(history: &History, prompt: Option<&str>) -> Result<Option<Event>, Error> {
    let Some(prompt) = prompt else {
        return Ok(None);
    };
    if prompt.trim().is_empty() {
        return Err(Error::other("the prompt is empty"));
    }
    if !Requests::of(&history.asked).is_new(prompt) {
        return Ok(None);
    }
    let earlier = history.asked.iter().map(|part| part.text.as_str());
    ensure_fits(earlier, prompt)?;
    Ok(Some(Event::PromptAdded(PromptAdded {
        prompt: prompt.to_owned(),
    })))
}

#[cfg(test)]
mod tests;
