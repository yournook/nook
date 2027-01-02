use std::time::SystemTime;

use nook_protocol::cause::{CauseKind, Place};
use nook_protocol::event::{RefChange, Signal, Subject};
use nook_protocol::issue::known::IssueRef;
use nook_protocol::pull_request::PullRequestUnreachable;
use nook_protocol::reason::ReasonId;
use nook_protocol::task::TaskId;

use super::signals::is_about_a_sentence;
use crate::doc::{LineKind, LineOf};
use crate::motion::Mark;
use crate::reader::Source;
use crate::seen::Looked;
use crate::text::{fit, fit_end, sentence};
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

/// One reason why the task needs the user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Said {
    pub(crate) id: ReasonId,
    pub(crate) title: String,
    /// What is special about it. It can be empty.
    pub(crate) says: String,
    pub(crate) line: Option<LineOf>,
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
    /// What a person wrote on a line, with its number.
    LineNote(u64),
    Message(u32),
    /// A refused operation, by its place among those of the run.
    Refused(u32, usize),
    /// Nook refused more in a run than are items.
    RefusedEarlier(u32),
    Operations(u32),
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
    /// Why the task needs the user to look at it. Empty if it does not.
    pub(crate) whys: Vec<Said>,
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
    /// Of a note of a person.
    pub(super) place: Option<LineOf>,
}

impl Item {
    pub(super) fn new(id: ItemId, text: impl Into<String>, show: Show) -> Self {
        let text = text.into();
        Self {
            id,
            mark: None,
            beside: String::new(),
            whys: Vec::new(),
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
            place: None,
        }
    }

    pub(crate) fn was_looked_at(&self, looked: &Looked) -> bool {
        !self.whys.is_empty() && self.whys.iter().all(|why| looked.contains(&why.id))
    }

    pub(crate) fn signal(&self) -> Option<&Signal> {
        match &self.id {
            ItemId::Signal(signal) => Some(signal),
            _ => None,
        }
    }

    /// The line of the patch that it is about.
    pub(super) fn line(&self) -> Option<LineOf> {
        self.place.or_else(|| self.lines().next())
    }

    /// Those that its reasons are about, in their order.
    pub(crate) fn lines(&self) -> impl Iterator<Item = LineOf> {
        self.whys.iter().filter_map(|why| why.line)
    }

    /// The `other` one is about the same file or gate. What shows this one stays.
    pub(super) fn join(&mut self, other: Self) {
        for why in &other.whys {
            if self.whys.iter().all(|own| own.title != why.title) {
                self.text = format!("{}, {}", self.text, why.title);
            }
        }
        // The line of one of them says nothing about the others.
        if let Some(Subject::File { path, .. }) = self.signal().and_then(|it| it.subject.as_ref()) {
            self.about = Some(path.clone());
        }
        self.beside.clear();
        let notes = [self.note.take(), other.note].into_iter().flatten();
        self.note = Some(notes.collect::<Vec<_>>().join("\n")).filter(|note| !note.is_empty());
        self.whys.extend(other.whys);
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

    /// What it is about, in so many columns. The end of a path matters most.
    pub(crate) fn fit_about(&self, room: usize) -> Option<String> {
        let about = self.about.as_deref()?;
        let is_sentence = self.is_about_a_sentence();
        let fit = if is_sentence { fit } else { fit_end };
        Some(fit(about, room))
    }

    /// There is nothing to show but the reason itself.
    pub(crate) fn shows_only(&self, reason: &str) -> bool {
        matches!(&self.show, Show::Text(text) if sentence(text.trim()) == sentence(reason))
    }

    /// The beginning of a sentence matters most: why Nook refused an operation, or why the task
    /// needs the user.
    pub(crate) fn is_about_a_sentence(&self) -> bool {
        let is_text = matches!(self.show, Show::Text(_));
        matches!(self.id, ItemId::Refused(..))
            || is_text && matches!(self.id, ItemId::Cause(..))
            || self.signal().is_some_and(is_about_a_sentence)
    }

    pub(crate) fn grows(&self) -> bool {
        self.grows
    }
}
