use crate::task::TaskId;

/// An error about a fix by the agent of a task.
#[derive(Debug, thiserror::Error)]
pub enum FixError {
    /// Nothing is wrong with the task that its agent could fix, or not anymore.
    #[error("there is nothing left to fix about task {id}, so no agent was started")]
    NothingToFix { id: TaskId },
    /// Something else is wrong with the task than the user confirmed.
    #[error(
        "something else is wrong with task {id} by now, so no agent was started; look at it again"
    )]
    FaultsChanged { id: TaskId },
    /// Nook could not find out what a pull request conflicts with.
    #[error("Nook could not get the last commit of {base} from GitHub; try again in a moment")]
    BaseCommitMissing { base: String },
}
