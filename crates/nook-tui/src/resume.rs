//! Both resume and retry keep what the agent changed, and only a resume keeps the conversation.
//!
//! The dialog of a resume opens before the daemon has said whether it is possible, and becomes the
//! one of a retry if the task can only be retried.

use nook_client::text::one_line;
use nook_protocol::status::{IfResumed, TaskDetails};
use nook_protocol::transition::{Trigger, allows};

use crate::action::Action;
use crate::app::App;
use crate::form::{Form, Purpose};
use crate::preview::Preview;
use crate::text::sentence;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Possible {
    Resume(IfResumed),
    Retry {
        why: String,
    },
    /// The refusal has `why` in it, and ends with what the person can do instead.
    Neither {
        why: String,
        refusal: String,
    },
}

impl Possible {
    fn of(details: &TaskDetails) -> Self {
        let can_retry = allows(details.task.state, Trigger::Retry);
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
    pub(crate) possible: Preview<Possible>,
    /// Whether the user had written something when the daemon answered last.
    has_text: bool,
}

impl ForResume {
    pub(crate) fn has_no_way(&self) -> bool {
        matches!(self.possible.plan(), Some(Possible::Neither { .. }))
    }

    /// What the user wrote stays in it, so that they can copy it, also if nothing is possible.
    pub(crate) fn has_field(&self) -> bool {
        !self.has_no_way() || self.has_text
    }

    pub(crate) fn why_retry(&self) -> Option<&str> {
        match self.possible.plan() {
            Some(Possible::Retry { why }) => Some(why),
            _ => None,
        }
    }

    pub(crate) fn ensure_seen(&self) -> Result<(), String> {
        if self.possible.plan().is_some() && self.possible.seen().is_none() {
            return Err("What is possible has just been read. Look at it first.".to_owned());
        }
        Ok(())
    }
}

impl Form {
    /// What the user wrote stays in the field.
    pub(crate) fn take_possible(&mut self, details: &TaskDetails) {
        self.resume.possible.take(Box::new(Possible::of(details)));
        self.resume.has_text = self.text.text() != self.first;
        if self.resume.why_retry().is_some() || self.resume.has_no_way() {
            self.error = None;
        }
    }

    /// Below what the user has written.
    fn propose(&mut self, text: &str) {
        if self.text.text() == self.first {
            self.fill(text);
        } else if !text.is_empty() {
            self.text.append(&format!("\n\n{text}"));
        }
    }
}

impl App {
    pub(crate) fn retry_instead(&mut self) {
        let Some(mut form) = self.form.take() else {
            return;
        };
        if let Purpose::Act(Action::Resume, task) = form.purpose
            && form.resume.why_retry().is_some()
        {
            form.purpose = Purpose::Act(Action::Retry, task);
            if let Some(overview) = self.spaces.shown().live.task(task) {
                form.propose(&overview.text_for_retry());
            }
            self.ask_for_agents(&form);
        }
        self.form = Some(form);
    }
}

#[cfg(test)]
mod tests;
