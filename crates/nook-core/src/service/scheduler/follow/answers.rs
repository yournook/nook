//! Which of two answers of GitHub about the same pull request is the newer one.
//!
//! A command asks GitHub beside the round that follows it, and their answers can arrive in
//! any order. What a command does next goes by what is recorded, so that must be its own
//! answer or one that was asked for later. The order in which GitHub was asked decides. No
//! question survives a restart, so nothing of this has to be recorded.

use std::collections::HashMap;
use std::sync::{MutexGuard, PoisonError};

use crate::records::pull_request::PullRequestStatus;
use crate::records::task::TaskId;
use crate::repository::project::ProjectName;
use crate::service::scheduler::Scheduler;

/// The questions to GitHub about pull requests.
#[derive(Debug, Default)]
pub(in crate::service::scheduler) struct Questions {
    /// How many there were.
    asked: u64,
    /// The last question of each task whose answer was taken in.
    answered: HashMap<(ProjectName, TaskId), Question>,
}

/// One question to GitHub. A later one is greater.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Question(u64);

/// What GitHub said about a pull request.
pub(super) struct Answer {
    pub(super) to: Question,
    pub(super) status: PullRequestStatus,
}

impl Scheduler {
    /// Has to be called before GitHub is asked.
    pub(super) fn new_question(&self) -> Question {
        let mut questions = self.questions();
        questions.asked += 1;
        Question(questions.asked)
    }

    /// Whether the answer to `question` counts for the task `id`, which it does unless one to
    /// a later question was taken in. It is taken in with that.
    pub(super) fn takes_answer(
        &self,
        project: &ProjectName,
        id: TaskId,
        question: Question,
    ) -> bool {
        let mut questions = self.questions();
        let last = questions.answered.entry((project.clone(), id));
        let last = last.or_insert(question);
        *last = question.max(*last);
        *last == question
    }

    fn questions(&self) -> MutexGuard<'_, Questions> {
        let lock = self.0.questions.lock();
        lock.unwrap_or_else(PoisonError::into_inner)
    }
}
