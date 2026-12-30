//! What there is to look at in the details of a task.

use std::time::SystemTime;

use nook_protocol::cause::{CauseKind, Place};
use nook_protocol::event::{RefChange, Signal, Subject};
use nook_protocol::issue::known::IssueRef;
use nook_protocol::pull_request::PullRequestUnreachable;
use nook_protocol::task::TaskId;

use super::Reason;
use crate::doc::LineKind;
use crate::motion::Mark;
use crate::reader::Source;
use crate::theme::Hue;

/// What a thing means, which decides its color.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Tone {
    Waits,
    Bad,
    Good,
    Busy,
    Quiet,
}

impl Tone {
    pub(crate) fn hue(self) -> Hue {
        match self {
            Self::Waits => Hue::Yellow,
            Self::Bad => Hue::Red,
            Self::Good => Hue::Green,
            Self::Busy => Hue::Blue,
            Self::Quiet => Hue::Dim,
        }
    }
}

/// What tells an item from the others, also after the results have changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum ItemId {
    Asked,
    WholeText,
    /// How the issue on GitHub differs from what the task got.
    IssueNow,
    /// Why the issue on GitHub does not have the state of the task.
    IssueNotWritten,
    Signal(Signal),
    /// Another cause of which the task needs the user, by its place among those of its kind.
    Cause(CauseKind, usize),
    /// All that was recorded about such a cause.
    Whole(CauseKind, usize),
    /// What the user does without a key, by its place among that.
    Yourself(usize),
    /// Where more can be seen about a cause.
    Place(Place),
    Reason,
    RiskRule(usize),
    PullRequest,
    Decision,
    Commit(String),
    /// A commit that no gate has seen, or one that the branch does not have anymore.
    NewCommit(String),
    /// What the worktree has besides its commits, by its place among that.
    WorktreeNow(usize),
    File(String),
    /// A step of a run, or a gate that has not started, which keeps its place when it
    /// does. A gate that kept its result has the step of an earlier run.
    Step(u32, String),
    /// What a step left running.
    Left(String),
    /// A branch that only moved forward to what the remote has.
    Pulled(RefChange),
    /// What the setup made and Git does not ignore.
    Made,
    /// The note of a run that is no signal, or not anymore.
    Note(u32),
    /// The last message of the agent of a run.
    Message(u32),
    /// An operation that Nook refused in a run, by its place among them.
    Refused(u32, usize),
    /// That Nook refused more in a run than are items.
    RefusedEarlier(u32),
    /// Every operation of the agent of a run.
    Operations(u32),
    /// Another task that this one depends on, or that needs it.
    Related(TaskId),
    /// An issue without a task that blocks that of the task.
    Blocker(IssueRef),
    /// Where the branch of the task started.
    Start,
    /// What Nook has moved out of the worktree and does not delete.
    KeptOutput,
    /// Every stop and start.
    History,
    /// What stands for all that is seldom needed.
    More,
}

/// What is shown of a chosen item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Show {
    Text(String),
    /// Lines that each have a kind, as the pull request has.
    Styled(Vec<(LineKind, String)>),
    Read(Source),
}

/// One thing to look at.
#[derive(Debug)]
#[cfg_attr(test, derive(Clone))]
pub(crate) struct Item {
    pub(super) id: ItemId,
    pub(crate) mark: Option<(Mark, Tone)>,
    pub(crate) text: String,
    /// What is said after the text, as far as there is room.
    pub(crate) beside: String,
    /// Why the task needs or needed the user, if it is about that.
    pub(crate) reason: Option<Reason>,
    /// Whether its text is dim, because it is a gate that has not run and does not wait.
    pub(crate) is_dim: bool,
    /// What is at the right end of the line.
    pub(crate) right: String,
    /// When it began, if it is a gate that runs. Then it shows there how long that is
    /// ago.
    pub(crate) runs_since: Option<SystemTime>,
    /// When it was found out, if it can be old. Then it shows there how long that is ago.
    pub(crate) found_at: Option<SystemTime>,
    /// What it is about, on a line of its own, such as a path.
    pub(crate) about: Option<String>,
    /// What is said above the text.
    pub(crate) note: Option<String>,
    /// The heading of the text.
    pub(crate) title: String,
    /// Why what the text says about GitHub is old, if it is.
    pub(crate) unreachable: Option<PullRequestUnreachable>,
    /// Whether its text is what is known about the pull request.
    pub(super) is_pull_request: bool,
    /// The page on GitHub that it opens, because it cannot be shown.
    pub(super) page: Option<String>,
    pub(super) show: Show,
    /// Whether the text is a log that still grows.
    pub(super) grows: bool,
}

impl Item {
    pub(super) fn new(id: ItemId, text: impl Into<String>, show: Show) -> Self {
        let text = text.into();
        Self {
            id,
            mark: None,
            beside: String::new(),
            reason: None,
            page: None,
            is_dim: false,
            right: String::new(),
            runs_since: None,
            found_at: None,
            about: None,
            note: None,
            unreachable: None,
            is_pull_request: false,
            title: text.clone(),
            text,
            show,
            grows: false,
        }
    }

    pub(crate) fn signal(&self) -> Option<&Signal> {
        match &self.id {
            ItemId::Signal(signal) => Some(signal),
            _ => None,
        }
    }

    /// The line of the file that it is about, from 1.
    pub(super) fn line(&self) -> Option<u32> {
        match &self.signal()?.subject {
            Some(Subject::File { line, .. }) => *line,
            _ => None,
        }
    }

    /// Whether it shows a log, which has two streams.
    pub(crate) fn is_log(&self) -> bool {
        matches!(self.show, Show::Read(Source::Log { .. }))
    }

    /// Whether its text is a path, whose end matters most.
    pub(crate) fn is_path(&self) -> bool {
        matches!(self.id, ItemId::File(_))
    }

    /// Whether it shows the operations of an agent.
    pub(crate) fn has_operations(&self) -> bool {
        matches!(self.show, Show::Read(Source::Operations { .. }))
    }

    /// Whether what it is about is a sentence, whose beginning matters most: why Nook refused an
    /// operation, or why the task needs the user.
    pub(crate) fn is_about_a_sentence(&self) -> bool {
        let is_text = matches!(self.show, Show::Text(_));
        matches!(self.id, ItemId::Refused(..)) || is_text && matches!(self.id, ItemId::Cause(..))
    }

    pub(crate) fn grows(&self) -> bool {
        self.grows
    }
}
