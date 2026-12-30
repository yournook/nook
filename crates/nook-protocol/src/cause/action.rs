//! What a person can do about a task, with what helps best first.

use serde::{Deserialize, Serialize};

/// Something that a person can do about a task.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Action {
    /// What it is, for a program.
    pub kind: ActionKind,
    /// The command to type. `None` if there is none, because it is done outside of Nook or in
    /// another task.
    pub command: Option<String>,
    /// What it does, in a few words. It can have the text of an error, such as why the agent cannot
    /// go on in its conversation, which can name a file.
    pub does: String,
    /// Whether it takes the task on: the first one, and each decision right after it. The others
    /// can be done instead.
    #[serde(default)]
    pub goes_on: bool,
}

/// What an [`Action`] is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, strum::VariantArray)]
#[serde(rename_all = "snake_case")]
pub enum ActionKind {
    /// Answers the agent in its terminal.
    Attach,
    Approve,
    Reject,
    /// Lets the agent fix what is wrong.
    Fix,
    /// Lets the agent go on in its conversation.
    Resume,
    /// Starts the agent in a new conversation.
    Retry,
    /// Runs the gates again.
    Recheck,
    /// Runs those that ran out of time again, with more of it.
    MoreTime,
    /// Brings in the last changes of the earlier tasks.
    Update,
    /// Pushes the task, and opens a pull request if none is open.
    OpenPullRequest,
    /// Puts the pull request into the merge queue again.
    Merge,
    /// Takes something away from what the task waits for.
    Change,
    /// Corrects another task.
    CorrectOther,
    /// Corrects the settings, without which Nook refuses what would help.
    CorrectSettings,
    /// Waits with a command that would help, because something holds it back for now.
    Wait,
    /// Changes something on GitHub.
    #[serde(rename = "on_github")]
    OnGitHub,
    /// Closes the task and removes its worktree.
    Clean,
    /// Gives the task up.
    Drop,
}
