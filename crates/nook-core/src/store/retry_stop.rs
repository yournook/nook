//! What the event store decides about a stop of the automatic retries, see
//! [`crate::retry_stop`].

use super::EventStore;
use crate::Error;
use crate::event::{
    Event, PromptAdded, Rescheduled, RetriesAllowed, Retry, RetryTakenOver, TakenConversation,
};
use crate::retry_stop::RetryStop;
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

    /// Makes the automatic retry for which the task `id` waits in the queue the run `retry` that a
    /// person asked for, with what they decided about its `conversation`. Its prompt is what they
    /// wrote for it. That is recorded also if they repeat an earlier text: an agent that goes on in
    /// its conversation is told only what was written since.
    ///
    /// # Errors
    ///
    /// Fails, and changes nothing, unless the stop of the automatic retries holds the retry back,
    /// and as [`EventStore::history`] does.
    pub(crate) fn take_over_retry(
        &mut self,
        id: TaskId,
        retry: Retry,
        conversation: Option<TakenConversation>,
    ) -> Result<Task, Error> {
        let is_other = self.history(id)?.agent() != Some(&*retry.agent);
        let taken = self.append(|tasks| {
            let task = tasks.task(id)?;
            if !tasks.is_held_retry(task) {
                return Ok(None);
            }
            let mut events = Vec::new();
            if let Some(prompt) = retry.prompt {
                events.push(Event::PromptAdded(PromptAdded { prompt }));
            }
            if is_other {
                events.push(Event::Rescheduled(Rescheduled {
                    priority: task.priority,
                    after: task.after.clone(),
                    sets_priority: false,
                    agent: Some(retry.agent),
                }));
            }
            events.push(Event::RetryTakenOver(RetryTakenOver { conversation }));
            Ok(Some((id, events)))
        })?;
        taken.ok_or_else(|| {
            Error::other(format!(
                "the automatic retry of task {id} is not held back anymore, so nothing was \
                 changed; look at the task again"
            ))
        })
    }
}

#[cfg(test)]
mod tests;
