use nook_protocol::status::TaskDetails;
use nook_protocol::task::Task;
use serde::{Deserialize, Serialize};

use super::{Review, has_news};

/// What the agent made in one run. The lines of a note, and what was seen, are about one of these.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Attempt {
    pub run: u32,
    pub commit: Option<String>,
}

impl Attempt {
    #[must_use]
    pub fn of(details: &TaskDetails) -> Self {
        Self {
            run: details.runs,
            commit: details.commit.clone(),
        }
    }
}

/// The details of a task as they were read once. A reason is named by its place among the reasons,
/// so what was asked for in one edition says nothing in another.
#[derive(Debug, Clone)]
pub struct Reading {
    edition: u64,
    /// As it was right before the details were read.
    task: Task,
    details: TaskDetails,
}

impl Reading {
    /// The `task` is the one from before the `details` were asked for.
    #[must_use]
    pub fn after(before: Option<&Self>, task: Task, details: TaskDetails) -> Self {
        Self {
            edition: before.map_or(1, |it| it.edition + 1),
            task,
            details,
        }
    }

    #[must_use]
    pub fn edition(&self) -> u64 {
        self.edition
    }

    #[must_use]
    pub fn details(&self) -> &TaskDetails {
        &self.details
    }

    #[must_use]
    pub fn attempt(&self) -> Attempt {
        Attempt::of(&self.details)
    }

    #[must_use]
    pub fn review(&self, now: &Task) -> Review {
        Review::of(now, &self.details)
    }

    /// The details have to be read again.
    #[must_use]
    pub fn is_old(&self, now: &Task) -> bool {
        has_news(&self.task, now)
    }

    /// Whether what was asked for in the `edition` is about what is shown `now`. If not, it is
    /// neither shown nor noted as seen.
    #[must_use]
    pub fn still_is(&self, edition: u64, now: &Task) -> bool {
        self.edition == edition && !self.is_old(now)
    }

    /// Which reason stays open when this replaces `before`. Those of another attempt are others, so
    /// it begins with the first one, also if the attempt had none while it ran.
    #[must_use]
    pub fn open_reason(
        &self,
        before: Option<&Self>,
        open: Option<usize>,
        now: &Task,
    ) -> Option<usize> {
        let reasons = self.review(now).reasons;
        let before = before.filter(|it| it.attempt() == self.attempt());
        let before = before.map_or_else(Vec::new, |it| it.review(now).reasons);
        if before.is_empty() {
            return (!reasons.is_empty()).then_some(0);
        }
        let open = before.into_iter().nth(open?)?.id;
        reasons.iter().position(|reason| reason.id == open)
    }
}
