/// An error about the changes in the worktree of a conversation.
#[derive(Debug, thiserror::Error)]
pub enum ChangesError {
    /// What the agent of a conversation changed could not be found out.
    #[error("could not read the changes: {detail}")]
    ReadChanges { detail: String },
}
