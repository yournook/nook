//! Choosing between resume and retry.
//!
//! Both keep what the agent changed, and only a resume keeps the conversation. Whether a task
//! can be resumed is for the daemon to say. Its dialog opens before that is known, and becomes
//! the one of a retry if the task can only be retried.

use nook_client::text::one_line;
use nook_protocol::status::{IfResumed, TaskDetails};
use nook_protocol::task::Task;

use crate::action::Action;
use crate::app::App;
use crate::field::Field;
use crate::form::{Form, Purpose, sentence};
use crate::preview::Preview;

/// What the dialog proposes for an agent that starts over after a usage limit. Without it, the
/// agent gets only the first prompt, as if nothing had happened.
pub(crate) const AFTER_LIMIT: &str = "The last run stopped at a usage limit. What it changed is still in \
                           the worktree. Look at that first, and go on from there.";

/// What is possible for a task that a person wants to resume.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Possible {
    /// Its agent goes on in the conversation.
    Resume(IfResumed),
    /// It can only be retried, because of this.
    Retry { why: String },
    /// It can be neither resumed nor retried. The refusal has `why` in it, and ends with what the
    /// person can do instead.
    Neither { why: String, refusal: String },
}

impl Possible {
    fn of(details: &TaskDetails) -> Self {
        let can_retry = Action::Retry.is_allowed_in(details.task.state);
        match (&details.cannot_resume, details.refusal_to_resume()) {
            (Some(why), _) if can_retry => Self::Retry { why: one_line(why) },
            (Some(why), Some(refusal)) => Self::Neither {
                why: one_line(why),
                refusal: sentence(&one_line(&refusal)),
            },
            _ => Self::Resume(details.if_resumed.clone().unwrap_or_default()),
        }
    }
}

/// What only the dialog for a resume has, also once it is one for a retry.
#[derive(Debug, Default)]
#[cfg_attr(test, derive(Clone))]
pub(crate) struct ForResume {
    /// What is possible, or why that is not known, once the daemon has answered.
    pub(crate) possible: Preview<Possible>,
    /// Whether the user had written something when the daemon answered last.
    has_text: bool,
}

impl ForResume {
    /// Whether the task can be neither resumed nor retried.
    pub(crate) fn has_no_way(&self) -> bool {
        matches!(self.possible.plan(), Some(Possible::Neither { .. }))
    }

    /// Whether the dialog of a resume has a field. What the user wrote stays in it, so that
    /// they can copy it, also if nothing is possible.
    pub(crate) fn has_field(&self) -> bool {
        !self.has_no_way() || self.has_text
    }

    /// Why the task can only be retried, if the user wanted to resume it.
    pub(crate) fn why_retry(&self) -> Option<&str> {
        match self.possible.plan() {
            Some(Possible::Retry { why }) => Some(why),
            _ => None,
        }
    }

    /// Refuses as long as the user does not have on the screen what is possible.
    pub(crate) fn ensure_seen(&self) -> Result<(), String> {
        if self.possible.plan().is_some() && self.possible.seen().is_none() {
            return Err("What is possible has just been read. Look at it first.".to_owned());
        }
        Ok(())
    }
}

/// What Nook proposes for a retry of `overview`, because the agent does not remember it.
pub(crate) fn text_for_retry(overview: &Task) -> String {
    match (&overview.prompt, overview.rejection()) {
        (Some(_), Some(reason)) => format!("The last attempt was rejected: {reason}"),
        (Some(_), None) if overview.stopped_at_limit.is_some() => AFTER_LIMIT.to_owned(),
        _ => String::new(),
    }
}

impl Form {
    /// Takes in what is possible for the task. What the user wrote stays.
    pub(crate) fn take_possible(&mut self, details: Result<&TaskDetails, String>) {
        let possible = details.map(|details| Box::new(Possible::of(details)));
        self.resume.possible.take(possible);
        self.resume.has_text = self.text.text() != self.first;
        if self.resume.why_retry().is_some() || self.resume.has_no_way() {
            // It says so itself now.
            self.error = None;
        }
        self.keep_a_row();
    }

    /// Puts `text` into the field, below what the user has written.
    fn propose(&mut self, text: &str) {
        if self.text.text() == self.first {
            self.text = Field::lines();
            self.text.insert(text);
            self.text.text().clone_into(&mut self.first);
        } else if !text.is_empty() {
            self.text.append(&format!("\n\n{text}"));
        }
    }
}

impl App {
    /// Makes the open dialog for a resume one for a retry, if the daemon said that nothing
    /// else is possible.
    pub(crate) fn retry_instead(&mut self) {
        let Some(mut form) = self.form.take() else {
            return;
        };
        if let Purpose::Act(Action::Resume, task) = form.purpose
            && form.resume.why_retry().is_some()
        {
            form.purpose = Purpose::Act(Action::Retry, task);
            if let Some(overview) = self.spaces.shown().live.task(task) {
                form.propose(&text_for_retry(overview));
            }
            self.ask_for_agents(&form);
        }
        self.form = Some(form);
    }
}

#[cfg(test)]
mod tests;
