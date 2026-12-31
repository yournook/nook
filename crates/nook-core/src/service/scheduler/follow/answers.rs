//! Which of two answers of GitHub about the same pull request is the newer one.
//!
//! A command asks GitHub beside the round that follows it, and their answers can arrive in any
//! order. The order in which GitHub was asked decides. No question survives a restart, so nothing
//! of this has to be recorded.

use std::collections::HashMap;
use std::sync::{MutexGuard, PoisonError};

use crate::records::pull_request::PullRequestStatus;
use crate::records::task::TaskId;
use crate::repository::project::ProjectName;
use crate::service::scheduler::Scheduler;

#[derive(Debug, Default)]
pub(in crate::service::scheduler) struct Questions {
    asked: u64,
    answered: HashMap<(ProjectName, TaskId), Question>,
}

/// A later question is greater.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Question(u64);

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

    /// An answer does not count if one to a later question was taken in. One that counts is taken
    /// in with this.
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
