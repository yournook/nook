//! How far a task is, for a client that shows it with a mark.

use super::{Task, TaskState};

/// How the whole task stands, or one part of its way.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sign {
    /// It has not begun.
    Open,
    /// Nook runs it now.
    Runs,
    /// It ended well.
    Good,
    /// It did not pass, or a person did not accept it.
    Bad,
    /// It broke off.
    Broken,
    /// A person has to look at it.
    Asks,
    /// It was not needed, or nobody needs it anymore.
    Without,
}

/// How far a task is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Progress {
    /// The task as a whole.
    pub task: Sign,
    pub agent: Sign,
    pub gates: Sign,
    /// The decision of a person.
    pub person: Sign,
}

impl Task {
    /// How far the task is. What Nook goes on with by itself asks nobody.
    #[must_use]
    pub fn progress(&self) -> Progress {
        use Sign::{Asks, Bad, Broken, Good, Open, Runs, Without};
        let asks = self.needs_person();
        // What a person approved can have failed its gates.
        let gates = match self.checks_passed {
            Some(true) => Good,
            Some(false) => Bad,
            None => Without,
        };
        let before = self.previous_state;
        let approved = if before == Some(TaskState::NeedsReview) {
            Good
        } else {
            Without
        };
        let (task, [agent, gates, person]) = match self.state {
            // It would wait forever.
            TaskState::Waiting | TaskState::Queued if asks => (Asks, [Open, Open, Asks]),
            TaskState::Waiting | TaskState::Queued => (Open, [Open; 3]),
            TaskState::Running if asks => (Asks, [Asks, Open, Open]),
            TaskState::Preparing | TaskState::Running => (Runs, [Runs, Open, Open]),
            // Nook runs nothing for it now.
            TaskState::Verifying if self.waiting_check.is_some() => (Open, [Good, Open, Open]),
            TaskState::Verifying => (Runs, [Good, Runs, Open]),
            TaskState::NeedsReview => (Asks, [Good, gates, Asks]),
            TaskState::Failed => {
                // If its conversation could not go on, it is as far as it was before the resume.
                let resumed = self.before_resume.as_ref();
                let steps = match self.verdict_state() {
                    _ if self.rejection().is_some() => [Good, gates, Bad],
                    TaskState::Passed | TaskState::NeedsReview => [Good, gates, Asks],
                    TaskState::Error => in_error(resumed.and_then(|it| it.previous_state)),
                    TaskState::Dropped => [Open; 3],
                    _ => [Good, Bad, Asks],
                };
                (Bad, steps)
            }
            TaskState::Error => (Broken, in_error(before)),
            TaskState::Passed if asks => (Asks, [Good, gates, approved]),
            TaskState::Passed | TaskState::Merged => (Good, [Good, gates, approved]),
            TaskState::Cleaned | TaskState::Dropped => (Without, [Open; 3]),
        };
        let goes_on = self.next_start().is_some();
        Progress {
            task,
            agent,
            gates,
            person: if goes_on && person == Asks {
                Open
            } else {
                person
            },
        }
    }
}

/// The parts of the way of a task that ended in an error in the state `before`.
fn in_error(before: Option<TaskState>) -> [Sign; 3] {
    if before == Some(TaskState::Verifying) {
        [Sign::Good, Sign::Broken, Sign::Asks]
    } else {
        [Sign::Broken, Sign::Open, Sign::Asks]
    }
}

#[cfg(test)]
mod tests;
