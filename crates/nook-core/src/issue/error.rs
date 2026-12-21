/// An error about an issue that a task is started from.
#[derive(Debug, thiserror::Error)]
pub enum IssueError {
    /// GitHub does not tell whether the issue or the whole repository is missing or hidden.
    #[error(
        "GitHub has no issue #{number} in {repository} that your login can see; `gh auth status` shows the login"
    )]
    IssueNotFound { number: u64, repository: String },
    /// The number is one of a pull request.
    #[error("#{number} is a pull request and not an issue")]
    NotAnIssue { number: u64 },
    /// The issue is in another repository by now.
    #[error("issue #{number} was moved to {url}")]
    IssueMoved { number: u64, url: String },
}
