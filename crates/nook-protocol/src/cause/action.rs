//! What a person can do about a task, with what helps best first.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Action {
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, strum::VariantArray)]
#[serde(rename_all = "snake_case")]
pub enum ActionKind {
    Attach,
    Approve,
    Reject,
    Fix,
    Resume,
    Retry,
    Recheck,
    /// Runs those that ran out of time again, with more of it.
    MoreTime,
    Update,
    /// Pushes the task, and opens a pull request if none is open.
    OpenPullRequest,
    Merge,
    /// Takes something away from what the task waits for.
    Change,
    CorrectOther,
    /// Corrects the settings, without which Nook refuses what would help.
    CorrectSettings,
    /// Waits with a command that would help, because something holds it back for now.
    Wait,
    /// Changes something on GitHub.
    #[serde(rename = "on_github")]
    OnGitHub,
    Clean,
    Drop,
}
