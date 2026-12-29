//! What is recorded when a task takes in the pull request of another one that merges by itself.

use serde::{Deserialize, Serialize};

#[cfg(doc)]
use crate::event::Event;
use crate::task::TaskId;

/// The data of [`Event::TaskTakenIn`]. The task comes after another one from now on, as if a person
/// had said so when it was made, because Nook lets its agent merge the changes of that one. Recorded
/// with the [conflict](crate::earlier::event::UpdateConflict) and the question to the agent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskTakenIn {
    /// The other task.
    pub task: TaskId,
    /// The number of its pull request.
    pub pull_request: u64,
    /// Its commit, which is the last one of that pull request.
    pub commit: String,
    /// The files in which the two conflicted, each on one line.
    #[serde(deserialize_with = "crate::github::files")]
    pub files: Vec<String>,
}

#[cfg(test)]
pub(crate) mod samples {
    use super::TaskTakenIn;
    use crate::event::Event;
    use crate::protocol::Response;
    use crate::protocol::samples::sample_recorded;
    use crate::task::TaskId;

    pub(crate) fn all() -> Vec<Response> {
        vec![sample_recorded(80, Event::TaskTakenIn(sample_taken_in()))]
    }

    pub(crate) fn sample_taken_in() -> TaskTakenIn {
        TaskTakenIn {
            task: TaskId::new(1).unwrap(),
            pull_request: 40,
            commit: "c2".to_owned(),
            files: vec!["src/lib.rs".to_owned()],
        }
    }
}
