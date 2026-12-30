//! What a person writes for a task that no agent works on yet.
//!
//! As long as a task has not started, they can change what it is asked. Once it waits for a retry
//! or a resume that Nook starts by itself, they can add to what that is told. Neither starts
//! anything, and neither changes when the task starts. What a task that has started was first asked
//! is never changed. For a task that has stopped for good, there is a resume or a retry with a text.
//!
//! The store decides which of the two it is, in the same step in which it records the text. So a
//! task that starts meanwhile either gets the new text, or the person is told that they are too
//! late.

use serde::{Deserialize, Serialize};

use crate::Error;
use crate::event::{Event, PromptAdded, PromptChanged};
use crate::next_start::StartReason;
use crate::status::TaskReport;
use crate::task::{Task, TaskState};

pub(crate) mod event;

/// What a person can do about the text of a task.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PromptEdit {
    /// Change what it is asked, because it has not started.
    Change,
    /// Add to what the next run is told that Nook starts by itself.
    Add,
}

/// A text that a person wrote for a task.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewPrompt {
    /// What they wrote.
    pub text: String,
    /// What they saw when they wrote it. If the task is not like that anymore, nothing changes.
    /// Without it, the state of the task decides what happens to the text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expects: Option<Expected>,
}

/// What a person saw before they wrote a text for a task.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Expected {
    /// The task had not started and was asked this, or nothing if it is a conversation.
    Unstarted(Option<String>),
    /// It waited for a run that Nook starts by itself: an automatic retry, or a resume after a
    /// limit.
    AutoRetry,
}

impl TaskReport {
    /// What the text did that the task has just taken, if this is the answer to that.
    #[must_use]
    pub fn took_text(&self) -> PromptEdit {
        if self.state.is_pending() && self.starts.queued_by.is_none() {
            PromptEdit::Change
        } else {
            PromptEdit::Add
        }
    }

    /// Why Nook starts the task by itself, or did so while it still waits, if that is so.
    #[must_use]
    pub fn started_by_nook(&self) -> Option<StartReason> {
        let next = self.starts.next_start.map(|next| next.why);
        let failed = self.starts.start_failed.as_ref().map(|failed| failed.why);
        next.or(failed).or(self.starts.queued_by)
    }
}

impl Task {
    /// What a person can do about the text of the task now, or `None` if a text needs a new run
    /// or comes too late.
    #[must_use]
    pub fn prompt_edit(&self) -> Option<PromptEdit> {
        if self.never_ran() {
            // Without either, no agent works on it: Nook tries the gates.
            let has_agent = self.prompt.is_some() || self.interactive;
            has_agent.then_some(PromptEdit::Change)
        } else if self.state.is_pending() {
            self.queued_by().map(|_| PromptEdit::Add)
        } else {
            self.planned_start().map(|_| PromptEdit::Add)
        }
    }

    /// Whether what Nook starts next, or lets wait, is a resume after a limit.
    #[must_use]
    pub fn resumes_after_limit(&self) -> bool {
        let next = self.planned_start().map(|next| next.why);
        next.or(self.queued_by()) == Some(StartReason::LimitOver)
    }

    /// What is recorded if a person writes `new` for the task as it is now, or `None` if that is
    /// what it is asked already.
    ///
    /// # Errors
    ///
    /// Fails if the text of a task in this state cannot be changed, if it is no longer what the
    /// person saw, or if the new one is empty.
    pub fn take_prompt(&self, new: &NewPrompt) -> Result<Option<Event>, Error> {
        let id = self.id;
        let edit = self.prompt_edit();
        let is_as_seen = match &new.expects {
            None => true,
            Some(Expected::Unstarted(_)) => edit == Some(PromptEdit::Change),
            Some(Expected::AutoRetry) => edit == Some(PromptEdit::Add),
        };
        let edit = { edit.filter(|_| is_as_seen) }.ok_or_else(|| self.refuse_prompt())?;
        if let Some(Expected::Unstarted(seen)) = &new.expects
            && *seen != self.prompt
        {
            return Err(Error::other(format!(
                "what task {id} is asked was changed meanwhile, so nothing was changed now; look \
                 at it again"
            )));
        }
        let text = Some(&new.text).filter(|text| !text.trim().is_empty());
        match (edit, text) {
            // The user says it on the terminal.
            (PromptEdit::Change, None) if self.interactive => {}
            (_, None) => return Err(Error::other("the prompt is empty")),
            (PromptEdit::Change, Some(_)) => {}
            (PromptEdit::Add, Some(text)) => {
                let prompt = text.clone();
                return Ok(Some(Event::PromptAdded(PromptAdded { prompt })));
            }
        }
        let prompt = text.cloned();
        let is_new = prompt != self.prompt;
        Ok(is_new.then_some(Event::PromptChanged(PromptChanged { prompt })))
    }

    /// Why a text for the task comes too late, or needs a run of its own.
    #[must_use]
    pub fn refuse_prompt(&self) -> Error {
        let (id, state) = (self.id, self.state);
        // The task takes a text, but not as the person saw it.
        let now = self.prompt_edit().map(|edit| match edit {
            PromptEdit::Change => "has not started",
            PromptEdit::Add if self.resumes_after_limit() => "waits for a resume by Nook now",
            PromptEdit::Add => "waits for an automatic retry now",
        });
        Error::other(if let Some(now) = now {
            format!("task {id} is {state} and {now}, so nothing was changed; look at it again")
        } else if state.is_active() {
            format!("task {id} has started already and is {state}, so nothing was changed")
        } else if self.never_ran() {
            format!("task {id} runs only the gates, so no agent gets a text")
        } else if state.is_pending() {
            format!(
                "task {id} has run before and is {state} for a run that you asked for, so \
                 nothing was changed"
            )
        } else if matches!(state, TaskState::Cleaned | TaskState::Merged) {
            format!("task {id} is {state}, so nothing was changed")
        } else {
            format!(
                "task {id} is {state}, and Nook does not start it by itself; \
                 `nook task resume --or-retry {id} PROMPT` starts its agent with your text"
            )
        })
    }
}

#[cfg(test)]
mod tests;
