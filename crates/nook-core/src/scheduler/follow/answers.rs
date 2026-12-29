//! Which of two answers of GitHub about the same pull request is the newer one.
//!
//! A command asks GitHub beside the round that follows it, and their answers can arrive in
//! any order. What a command does next goes by what is recorded, so that must be its own
//! answer or one that was asked for later. The order in which GitHub was asked decides. No
//! question survives a restart, so nothing of this has to be recorded.
//!
//! When the last answer came is kept too, because only a change of what GitHub says is recorded. So
//! what is recorded does not say whether it still holds.

use std::collections::HashMap;
use std::sync::{MutexGuard, PoisonError};
use std::time::{Duration, SystemTime};

use super::INTERVAL;
use crate::project::ProjectName;
use crate::pull_request::PullRequestStatus;
use crate::scheduler::Scheduler;
use crate::task::TaskId;

/// How old an answer may be to count as what GitHub says now. One or two rounds can fail or take long.
const MAX_AGE: Duration = INTERVAL.saturating_mul(3);

/// The questions to GitHub about pull requests.
#[derive(Debug, Default)]
pub(crate) struct Questions {
    /// How many there were.
    asked: u64,
    /// The last question of each task whose answer was taken in, and when it was.
    answered: HashMap<(ProjectName, TaskId), (Question, SystemTime)>,
}

impl Questions {
    /// Whether what is recorded about the pull request of the task `id` is what GitHub says `now`, as
    /// far as this daemon has heard it not long ago.
    pub(crate) fn knows(&self, project: &ProjectName, id: TaskId, now: SystemTime) -> bool {
        let answered = self.answered.get(&(project.clone(), id));
        answered.is_some_and(|&(_, at)| is_fresh(at, now))
    }
}

/// Whether an answer from `at` still counts `now`. Not if the clock was set back since.
fn is_fresh(at: SystemTime, now: SystemTime) -> bool {
    now.duration_since(at).is_ok_and(|age| age <= MAX_AGE)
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
        let now = SystemTime::now();
        let last = last.or_insert((question, now));
        *last = (question, now).max(*last);
        last.0 == question
    }

    fn questions(&self) -> MutexGuard<'_, Questions> {
        let lock = self.0.questions.lock();
        lock.unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests {
    use std::time::UNIX_EPOCH;

    use super::*;

    #[test]
    fn an_answer_counts_for_three_rounds_and_not_if_the_clock_was_set_back() {
        let at = UNIX_EPOCH + Duration::from_secs(1000);
        for (now, is_known) in [(999, false), (1000, true), (1180, true), (1181, false)] {
            let now = UNIX_EPOCH + Duration::from_secs(now);
            assert_eq!(is_fresh(at, now), is_known, "{now:?}");
        }
    }
}
