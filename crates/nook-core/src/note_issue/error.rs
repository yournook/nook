use crate::Error;
use crate::task::TaskId;

/// An error about an issue that is opened from the note of an agent.
#[derive(Debug, thiserror::Error)]
pub enum NoteIssueError {
    /// No agent of the task left a note, or not in the run that was asked for.
    #[error("{}", match run {
        Some(run) => format!("the agent of task {id} left no note in run {run}"),
        None => format!("the agent of task {id} left no note"),
    })]
    NoNote { id: TaskId, run: Option<u32> },
    /// An issue was opened from the note already, and one is enough.
    #[error("issue #{number} was opened from this note of task {id} already")]
    IssueOpenedAlready { id: TaskId, number: u64 },
    /// The title of an issue is blank.
    #[error("an issue needs a title")]
    MissingIssueTitle,
    /// The issue would go to another repository than the one that the user saw.
    #[error(
        "the issue would go to {now}, not to {shown} as shown, so nothing was sent; look at it again"
    )]
    IssueRepositoryChanged { shown: String, now: String },
    /// GitHub did not open the issue.
    #[error("no issue was opened in {repository}")]
    IssueNotOpened {
        repository: String,
        source: Box<Error>,
    },
}
