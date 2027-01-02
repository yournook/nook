//! The text of the item that is chosen.

use super::item::{Item, ItemId, Show};
use super::{Details, Pane, history};
use crate::doc::{Breaks, Doc, Kind, LineOf, Pager};
use crate::reader::{Piece, Source};
use crate::text::fold;

#[derive(Debug)]
#[cfg_attr(test, derive(Clone))]
pub(crate) enum TextState {
    Reading,
    Failed(String),
    /// The second one is only for the standard error.
    Ready(Box<[Pager; 2]>),
}

#[derive(Debug)]
#[cfg_attr(test, derive(Clone))]
pub(super) struct Text {
    pub(super) id: u64,
    pub(super) item: ItemId,
    pub(super) show: Show,
    pub(super) state: TextState,
    /// Only for the text of the history.
    pub(super) history: Option<history::History>,
    /// Whether the user asked for the standard error. If they did not choose, the standard output
    /// is shown unless it is empty.
    pub(super) stderr: Option<bool>,
}

/// `None` if it has to be read. That is a log or a patch, where each column counts. Everything else
/// was written in sentences, so it is broken between words.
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

    pub(crate) fn shows_stderr(&self) -> bool {
        let Some(text) = &self.text else {
            return false;
        };
        text.stderr.unwrap_or_else(|| match &text.state {
            TextState::Ready(pagers) => pagers[0].doc.is_empty() && !pagers[1].doc.is_empty(),
            TextState::Reading | TextState::Failed(_) => false,
        })
    }

    pub(crate) fn has_other_stream(&self) -> bool {
        let other = usize::from(!self.shows_stderr());
        self.current().is_some_and(Item::is_log)
            && matches!(self.text(), Some(TextState::Ready(pagers)) if !pagers[other].doc.is_empty())
    }

    pub(crate) fn switch_stream(&mut self) {
        let stderr = self.shows_stderr();
        if self.current().is_some_and(Item::is_log)
            && let Some(text) = &mut self.text
        {
            text.stderr = Some(!stderr);
        }
    }

    pub(crate) fn pager(&mut self) -> Option<&mut Pager> {
        let at = usize::from(self.shows_stderr());
        match &mut self.text.as_mut()?.state {
            TextState::Ready(pagers) => Some(&mut pagers[at]),
            TextState::Reading | TextState::Failed(_) => None,
        }
    }

    /// Begins at what is in view. Returns whether it is there.
    pub(crate) fn find(&mut self, text: &str) -> bool {
        self.search = Some(fold(text));
        if let Some(pager) = self.pager() {
            pager.forget_found();
        }
        self.find_again(true)
    }

    pub(crate) fn find_again(&mut self, forward: bool) -> bool {
        let Some(needle) = self.search.clone() else {
            self.go_on_to_line(forward);
            return true;
        };
        self.pager()
            .is_some_and(|pager| pager.find(&needle, forward))
    }

    /// To the next line that a reason for looking at this is about.
    fn go_on_to_line(&mut self, forward: bool) {
        let lines: Vec<_> = self
            .current()
            .map_or_else(Vec::new, |it| it.lines().collect());
        if let Some(pager) = self.pager() {
            pager.lead_on(&lines, forward);
        }
    }

    pub(crate) fn lead_to(&mut self, line: LineOf) {
        self.pane = Pane::Text;
        if let Some(pager) = self.pager() {
            pager.lead_to(line);
        }
    }
}
