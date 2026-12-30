//! The text of the item that is chosen: what is read of it, the lines that are shown, and what
//! the user looks for in it.

use super::item::{Item, ItemId, Show};
use super::{Details, Pane, history};
use crate::doc::{Breaks, Doc, Kind, Pager};
use crate::reader::{Piece, Source};
use crate::text::fold;

/// The section with the logs of the steps that are no gates.
pub(super) const LOGS: &str = "logs";

/// How far the text of the chosen item is.
#[derive(Debug)]
#[cfg_attr(test, derive(Clone))]
pub(crate) enum TextState {
    Reading,
    Failed(String),
    /// The text, or the standard output and the standard error.
    Ready(Box<[Pager; 2]>),
}

/// The text of the chosen item.
#[derive(Debug)]
#[cfg_attr(test, derive(Clone))]
pub(super) struct Text {
    /// The number that the reader answers with.
    pub(super) id: u64,
    /// The item that it is the text of.
    pub(super) item: ItemId,
    pub(super) show: Show,
    pub(super) state: TextState,
    /// What the text is made from, if it is that of the history.
    pub(super) history: Option<history::History>,
    /// Whether the user asked for the standard error, or for the standard
    /// output. Without it, the standard output is shown unless it is empty.
    pub(super) stderr: Option<bool>,
}

/// The text that `show` is, or `None` if it has to be read. What is read is a log or a
/// patch, where each column counts. Everything else was written in sentences, also the
/// code blocks and tables in what an agent said, so it is broken between words.
pub(super) fn doc_of(show: &Show) -> Option<Doc> {
    match show {
        Show::Read(_) => None,
        Show::Text(text) => {
            let mut doc = Doc::new(Kind::Plain);
            doc.push(text.as_bytes());
            Some(doc.broken(Breaks::BetweenWords))
        }
        Show::Styled(lines) => Some(Doc::written(lines)),
    }
}

impl Details {
    pub(crate) fn take_text(&mut self, reading: u64, pieces: Result<[Piece; 2], String>) {
        let about = self.current().and_then(Item::line);
        let grows = self.current().is_some_and(Item::grows);
        let Some(text) = self.text.as_mut().filter(|text| text.id == reading) else {
            return;
        };
        let pieces = match pieces {
            Ok(pieces) => pieces,
            Err(error) => {
                text.state = TextState::Failed(error);
                return;
            }
        };
        let (kind, breaks, at_the_end) = match text.show {
            Show::Read(Source::Log { .. }) => (Kind::Log, Breaks::Anywhere, true),
            Show::Read(Source::Operations { .. }) => (Kind::Operations, Breaks::Never, grows),
            _ => (Kind::Patch, Breaks::Anywhere, false),
        };
        let empty = || Pager::new(Doc::new(kind).broken(breaks), at_the_end);
        if !matches!(text.state, TextState::Ready(_)) {
            text.state = TextState::Ready(Box::new([empty(), empty()]));
        }
        if let TextState::Ready(pagers) = &mut text.state {
            for (pager, piece) in pagers.iter_mut().zip(pieces) {
                if piece.restarts {
                    *pager = empty();
                }
                pager.doc.push(&piece.bytes);
            }
            if let Some(line) = about {
                pagers[0].lead_to(line);
            }
        }
    }

    /// Moves in the part that has the keys: by items, or by rows of the text.
    pub(crate) fn move_by(&mut self, steps: isize) {
        match self.pane {
            Pane::List => self.step(steps),
            Pane::Text => {
                if let Some(pager) = self.pager() {
                    pager.scroll(steps);
                }
            }
        }
    }

    /// Moves to the last item or row, or else to the first.
    pub(crate) fn move_to_end(&mut self, last: bool) {
        match self.pane {
            Pane::List => self.choose(if last { usize::MAX } else { 0 }),
            Pane::Text => {
                if let Some(pager) = self.pager() {
                    if last {
                        pager.go_to_end();
                    } else {
                        pager.go_to_start();
                    }
                }
            }
        }
    }

    pub(crate) fn text(&self) -> Option<&TextState> {
        self.text.as_ref().map(|text| &text.state)
    }

    /// Whether the standard error is shown.
    pub(crate) fn shows_stderr(&self) -> bool {
        let Some(text) = &self.text else {
            return false;
        };
        text.stderr.unwrap_or_else(|| match &text.state {
            TextState::Ready(pagers) => pagers[0].doc.is_empty() && !pagers[1].doc.is_empty(),
            TextState::Reading | TextState::Failed(_) => false,
        })
    }

    /// Whether the one of the standard output and the standard error that is not
    /// shown has something in it.
    pub(crate) fn has_other_stream(&self) -> bool {
        let other = usize::from(!self.shows_stderr());
        self.current().is_some_and(Item::is_log)
            && matches!(self.text(), Some(TextState::Ready(pagers)) if !pagers[other].doc.is_empty())
    }

    /// Shows the other one of the standard output and the standard error.
    pub(crate) fn switch_stream(&mut self) {
        let stderr = self.shows_stderr();
        if self.current().is_some_and(Item::is_log)
            && let Some(text) = &mut self.text
        {
            text.stderr = Some(!stderr);
        }
    }

    /// The text in view, once it was read.
    pub(crate) fn pager(&mut self) -> Option<&mut Pager> {
        let at = usize::from(self.shows_stderr());
        match &mut self.text.as_mut()?.state {
            TextState::Ready(pagers) => Some(&mut pagers[at]),
            TextState::Reading | TextState::Failed(_) => None,
        }
    }

    /// Looks for `text` in the text from the beginning of what is in view on.
    /// Returns whether it is there.
    pub(crate) fn find(&mut self, text: &str) -> bool {
        self.search = Some(fold(text));
        if let Some(pager) = self.pager() {
            pager.forget_found();
        }
        self.find_again(true)
    }

    /// Goes to the next or the previous line that has what was looked for.
    pub(crate) fn find_again(&mut self, forward: bool) -> bool {
        let Some(needle) = self.search.clone() else {
            return true;
        };
        self.pager()
            .is_some_and(|pager| pager.find(&needle, forward))
    }
}
