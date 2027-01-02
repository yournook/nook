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

/// It stays the same after the results have changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum ItemId {
    Asked,
    WholeText,
    IssueNow,
    IssueNotWritten,
    Signal(Signal),
    /// Another cause of which the task needs the user, by its place among those of its kind.
    Cause(CauseKind, usize),
    /// All that was recorded about such a cause.
    Whole(CauseKind, usize),
    /// What the user does without a key, by its place.
    Yourself(usize),
    /// Where to see more about a cause.
    Place(Place),
    Reason,
    RiskRule(usize),
    PullRequest,
    Decision,
    Commit(String),
    /// A commit that no gate has seen, or one that the branch does not have anymore.
    NewCommit(String),
    WorktreeNow(usize),
    File(String),
    /// A gate that has not started keeps its place when it does. One that kept its result has the
    /// step of an earlier run.
    Step(u32, String),
    Left(String),
    /// A branch that only moved forward to what the remote has.
    Pulled(RefChange),
    Made,
    Note(u32),
    Message(u32),
    /// A refused operation, by its place among those of the run.
    Refused(u32, usize),
    /// Nook refused more in a run than are items.
    RefusedEarlier(u32),
    Operations(u32),
    /// Those of a run, or of all runs.
    Tokens(Option<u32>),
    /// This one depends on it, or it needs this one.
    Related(TaskId),
    Blocker(IssueRef),
    Start,
    KeptOutput,
    History,
    /// What stands for all that is seldom needed.
    More,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Show {
    Text(String),
    Styled(Vec<(LineKind, String)>),
    Read(Source),
}

#[derive(Debug)]
#[cfg_attr(test, derive(Clone))]
pub(crate) struct Item {
    pub(super) id: ItemId,
    pub(crate) mark: Option<(Mark, Tone)>,
    pub(crate) text: String,
    /// After the text, as far as there is room.
    pub(crate) beside: String,
    /// Only if it is about why the task needs or needed the user.
    pub(crate) reason: Option<Reason>,
    /// It is a gate that has not run and does not wait.
    pub(crate) is_dim: bool,
    /// At the right end of the line.
    pub(crate) right: String,
    /// Only for a gate that runs. The line shows at its right end how long that is ago.
    pub(crate) runs_since: Option<SystemTime>,
    /// Only if it can be old. The line shows at its right end how long that is ago.
    pub(crate) found_at: Option<SystemTime>,
    /// On a line of its own, such as a path.
    pub(crate) about: Option<String>,
    pub(crate) note: Option<String>,
    pub(crate) title: String,
    /// Set if what the text says about GitHub is old.
    pub(crate) unreachable: Option<PullRequestUnreachable>,
    pub(super) is_pull_request: bool,
    /// Opened on GitHub, because it cannot be shown.
    pub(super) page: Option<String>,
    pub(super) show: Show,
    /// The text is a log that still grows.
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

    pub(super) fn line(&self) -> Option<u32> {
        match &self.signal()?.subject {
            Some(Subject::File { line, .. }) => *line,
            _ => None,
        }
    }

    pub(crate) fn is_log(&self) -> bool {
        matches!(self.show, Show::Read(Source::Log { .. }))
    }

    /// The end of a path matters most.
    pub(crate) fn is_path(&self) -> bool {
        matches!(self.id, ItemId::File(_))
    }

    pub(crate) fn has_operations(&self) -> bool {
        matches!(self.show, Show::Read(Source::Operations { .. }))
    }

    /// The beginning of a sentence matters most: why Nook refused an operation, or why the task
    /// needs the user.
    pub(crate) fn is_about_a_sentence(&self) -> bool {
        let is_text = matches!(self.show, Show::Text(_));
        matches!(self.id, ItemId::Refused(..)) || is_text && matches!(self.id, ItemId::Cause(..))
    }

    pub(crate) fn grows(&self) -> bool {
        self.grows
    }
}
