//! Selecting text with the mouse, and copying it when the button is released.
//!
//! What is under the mouse stands still while the button is held: the press keeps a copy
//! of the text or of the screen of the agent, and that copy is drawn and scrolled until
//! the release. So what is copied is what was seen, whatever happens meanwhile.

use std::ops::Range;
use std::time::{Duration, SystemTime};

use ratatui::crossterm::event::{
    Event, KeyCode, KeyEventKind, MouseButton, MouseEvent, MouseEventKind,
};
use ratatui::layout::{Position, Rect};
use unicode_segmentation::UnicodeSegmentation;
use vt100::Screen;

use crate::app::{App, Bottom};
use crate::doc::{Breaks, Doc, LineKind, Pager};
use crate::talk::scroll_back;
use crate::text::width;

/// A press at the same place this soon after the last one selects more: a word, and then
/// a line.
const AGAIN: Duration = Duration::from_millis(500);

/// How often the text moves by a step while the mouse is beyond an edge.
const STEP: Duration = Duration::from_millis(50);

/// The most rows of one step. It has more the further away the mouse is.
const STEP_ROWS: u16 = 5;

/// How far the wheel moves the text.
const WHEEL_ROWS: isize = 3;

/// What is between two words, besides blanks. A path stays one word.
const SEPARATORS: &str = "'\"`|│:;,()[]{}<>、。「」（）";

/// A place in a text: before the cell `at` of a line. A character that is several cells,
/// such as a wide one on the screen of an agent or a tab, has its text in the first one,
/// and the others are empty.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Spot {
    pub(crate) line: usize,
    pub(crate) at: usize,
}

pub(crate) type Span = Range<Spot>;

/// The areas in which text can be selected. A selection stays in the one where it began.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Place {
    /// What is said above the text of the details.
    Note,
    /// The text of the details.
    Text,
    /// The changes beside a conversation.
    Changes,
    /// The screen of the agent.
    Agent,
    /// The screen of an agent that signs in to a new account.
    SignIn,
}

/// A press of the button: where and when it was, and how much it selects.
pub(crate) type Press = (Position, SystemTime, Unit);

/// How much one press selects.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Unit {
    Character,
    Word,
    Line,
}

/// The copy that stands still.
#[cfg_attr(test, derive(Clone))]
enum Still {
    Text(Pager),
    Agent {
        screen: Screen,
        /// How many rows have scrolled away from the screen. They are its first lines.
        above: usize,
        /// How many lines there are up to the last one with a text. The rows below it are
        /// empty.
        len: usize,
    },
}

impl Still {
    fn of_agent(screen: &Screen) -> Self {
        let mut screen = screen.clone();
        let offset = screen.scrollback();
        screen.set_scrollback(usize::MAX);
        let above = screen.scrollback();
        screen.set_scrollback(0);
        let rows = (0..screen.size().0.get()).rev();
        let empty = rows.take_while(|row| cells_of(&screen, *row).is_empty());
        let used = empty.last().unwrap_or(screen.size().0.get());
        screen.set_scrollback(offset);
        Self::Agent {
            screen,
            above,
            len: above + usize::from(used),
        }
    }

    fn len(&self) -> usize {
        match self {
            Self::Text(pager) => pager.doc.len(),
            Self::Agent { len, .. } => *len,
        }
    }

    /// The cells of a line, without the blanks that only fill a row of the agent.
    fn cells(&mut self, line: usize) -> Vec<String> {
        match self {
            Self::Text(pager) => pager.doc.cells(line),
            Self::Agent { screen, above, .. } => at_line(screen, *above, line, cells_of),
        }
    }

    /// Whether the next line only goes on with this one.
    fn goes_on(&mut self, line: usize) -> bool {
        match self {
            Self::Text(pager) => pager.doc.goes_on(line),
            Self::Agent { screen, above, .. } => at_line(screen, *above, line, Screen::row_wrapped),
        }
    }

    /// The character under the cell (`x`, `y`) of the area, which has this many `columns`
    /// and `rows`. To the left of a row it is the empty span before it, and to the right
    /// the one after it. The same goes for what is above and below all rows.
    fn under(&mut self, (x, y): (i32, i32), (columns, rows): (u16, u16)) -> Span {
        let rows = usize::from(rows);
        // The first cell of the row, the empty columns before it, and its characters with
        // their widths.
        let (line, from, indent, widths) = match self {
            Self::Text(pager) => {
                let mut shown = pager.view(usize::from(columns), rows, None);
                let below = usize::try_from(y).is_ok_and(|y| y >= shown.len());
                let row = usize::try_from(y).unwrap_or(0);
                let row = row.min(shown.len().saturating_sub(1));
                if shown.is_empty() {
                    let start = Spot { line: 0, at: 0 };
                    return start..start;
                }
                let row = shown.swap_remove(row);
                let widths: Vec<usize> = row.text.graphemes(true).map(width).collect();
                if below {
                    return empty(row.line, row.from + widths.len());
                }
                (row.line, row.from, row.indent, widths)
            }
            Self::Agent { screen, above, .. } => {
                let rows = rows.min(usize::from(screen.size().0.get()));
                let top = *above - screen.scrollback();
                let row = usize::try_from(y).unwrap_or(0).min(rows.saturating_sub(1));
                let below = usize::try_from(y).is_ok_and(|y| y >= rows);
                let line = top + row;
                let len = self.cells(line).len();
                if below {
                    return empty(line, len);
                }
                (line, 0, 0, vec![1; len])
            }
        };
        let is_right_of_it = usize::try_from(x).is_ok_and(|x| x >= indent);
        if !is_right_of_it || y < 0 {
            return empty(line, from);
        }
        let mut end = indent;
        let at = widths.iter().position(|width| {
            end += width;
            usize::try_from(x).is_ok_and(|x| x < end)
        });
        match at {
            Some(at) => self.character(Spot {
                line,
                at: from + at,
            }),
            None => empty(line, from + widths.len()),
        }
    }

    /// The whole character that the cell at `spot` is part of.
    fn character(&mut self, spot: Spot) -> Span {
        let cells = self.cells(spot.line);
        let begins = |at: &usize| !cells[*at].is_empty();
        let start = (0..=spot.at).rev().find(begins).unwrap_or(0);
        let end = (spot.at + 1..cells.len()).find(begins);
        let at = |at| Spot { at, ..spot };
        at(start)..at(end.unwrap_or(cells.len()))
    }

    /// The word that begins or ends with `character`, or that it is in. A separator is
    /// one of its own.
    fn word(&mut self, character: Span) -> Span {
        let Spot { line, at } = character.start;
        let cells = self.cells(line);
        let Some(kind) = cells.get(at).map(|cell| Kind::of(cell)) else {
            return character;
        };
        if kind == Kind::Separator {
            return character;
        }
        // An empty cell belongs to the one before.
        let ends = |cell: &String| !cell.is_empty() && Kind::of(cell) != kind;
        let mut start = Spot { line, at: 0 };
        let mut before = cells[..at].to_vec();
        loop {
            if let Some(other) = before.iter().rposition(ends) {
                let next = before[other + 1..].iter().position(|it| !it.is_empty());
                start.at = next.map_or(before.len(), |next| other + 1 + next);
                break;
            }
            if start.line == 0 || !self.goes_on(start.line - 1) {
                break;
            }
            start.line -= 1;
            before = self.cells(start.line);
        }
        let mut end = Spot { line, at };
        let mut after = cells;
        loop {
            if let Some(other) = after[end.at..].iter().position(ends) {
                end.at += other;
                break;
            }
            end.at = after.len();
            if !self.goes_on(end.line) {
                break;
            }
            end = Spot {
                line: end.line + 1,
                at: 0,
            };
            after = self.cells(end.line);
        }
        start..end
    }

    /// The whole line that `spot` is in, over all its rows.
    fn line(&mut self, spot: Spot) -> Span {
        let (mut first, mut last) = (spot.line, spot.line);
        while first > 0 && self.goes_on(first - 1) {
            first -= 1;
        }
        while self.goes_on(last) {
            last += 1;
        }
        let end = self.cells(last).len();
        Spot { line: first, at: 0 }..Spot {
            line: last,
            at: end,
        }
    }

    /// The text of `span`. It has a line break only where the text itself has one.
    fn text(&mut self, span: &Span) -> String {
        let mut text = String::new();
        let last = span.end.line.min(self.len().saturating_sub(1));
        for line in span.start.line..=last {
            let cells = self.cells(line);
            text.extend(cells[marked(span, line, cells.len())].iter().cloned());
            if line < last && !self.goes_on(line) {
                text.push('\n');
            }
        }
        text
    }

    fn scroll(&mut self, rows: isize) {
        match self {
            Self::Text(pager) => pager.scroll(rows),
            Self::Agent { screen, .. } => {
                let offset = screen.scrollback().saturating_add_signed(-rows);
                screen.set_scrollback(offset);
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Blank,
    Separator,
    Word,
}

impl Kind {
    fn of(cell: &str) -> Self {
        if cell.trim().is_empty() {
            Self::Blank
        } else if SEPARATORS.contains(cell) {
            Self::Separator
        } else {
            Self::Word
        }
    }
}

fn empty(line: usize, at: usize) -> Span {
    Spot { line, at }..Spot { line, at }
}

/// The cells of `line`, which has `len`, that are in `span`.
fn marked(span: &Span, line: usize, len: usize) -> Range<usize> {
    let cut = |spot: Spot| match spot.line.cmp(&line) {
        std::cmp::Ordering::Less => 0,
        std::cmp::Ordering::Equal => spot.at.min(len),
        std::cmp::Ordering::Greater => len,
    };
    cut(span.start)..cut(span.end)
}

/// Reads the row of `screen` that has `line`, with `above` rows above the screen.
fn at_line<T>(
    screen: &mut Screen,
    above: usize,
    line: usize,
    read: impl FnOnce(&Screen, u16) -> T,
) -> T {
    let offset = screen.scrollback();
    screen.set_scrollback(above.saturating_sub(line));
    let row = u16::try_from(line.saturating_sub(above)).unwrap_or(u16::MAX);
    let found = read(screen, row);
    screen.set_scrollback(offset);
    found
}

/// The cells of a row of an agent. The parser keeps the parts of some emoji in cells of
/// their own, which are one character here.
fn cells_of(screen: &Screen, row: u16) -> Vec<String> {
    let mut cells: Vec<String> = Vec::new();
    let mut last = 0;
    let mut written = 0;
    let goes_on = screen.row_wrapped(row);
    for column in 0..screen.size().1.get() {
        let Some(cell) = screen.cell(row, column) else {
            break;
        };
        let text = cell.contents();
        // A wide character that had no room left leaves its cell unwritten at the end of a
        // row that goes on. Blanks at the end of any other row only fill it.
        let is_text = if goes_on {
            cell.has_contents()
        } else {
            !text.trim().is_empty()
        };
        if is_text || cell.is_wide_continuation() {
            written = cells.len() + 1;
        }
        if cell.is_wide_continuation() {
            cells.push(String::new());
            continue;
        }
        let is_joined = !text.is_ascii()
            && cells.get(last).is_some_and(|before| {
                !before.is_empty() && format!("{before}{text}").graphemes(true).count() == 1
            });
        if is_joined {
            cells[last].push_str(text);
            cells.push(String::new());
        } else {
            last = cells.len();
            cells.push(if text.is_empty() { " " } else { text }.to_owned());
        }
    }
    cells.truncate(written);
    cells
}

/// What was selected since the button was pressed, until it is released.
#[cfg_attr(test, derive(Clone))]
pub(crate) struct Selection {
    pub(crate) place: Place,
    area: Rect,
    still: Still,
    unit: Unit,
    /// What the press selected, and what is under the mouse now.
    from: Span,
    to: Span,
    pointer: Position,
    /// When the text was moved last because the mouse was beyond an edge.
    moved_at: Option<SystemTime>,
}

impl std::fmt::Debug for Selection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Selection")
            .field("place", &self.place)
            .field("from", &self.from)
            .field("to", &self.to)
            .finish_non_exhaustive()
    }
}

impl Selection {
    fn new((place, area, still): (Place, Rect, Still), pointer: Position, unit: Unit) -> Self {
        let nothing = empty(0, 0);
        let mut selection = Self {
            place,
            area,
            still,
            unit,
            from: nothing.clone(),
            to: nothing,
            pointer,
            moved_at: None,
        };
        selection.to = selection.under_pointer();
        selection.from = selection.to.clone();
        selection
    }

    fn under_pointer(&mut self) -> Span {
        let Position { x, y } = self.pointer;
        let at = (
            i32::from(x) - i32::from(self.area.x),
            i32::from(y) - i32::from(self.area.y),
        );
        let character = self.still.under(at, (self.area.width, self.area.height));
        match self.unit {
            Unit::Character => character,
            Unit::Word => self.still.word(character),
            Unit::Line => self.still.line(character.start),
        }
    }

    /// What is selected, if anything is. A press selects nothing as long as the mouse is
    /// on the same character.
    pub(crate) fn span(&self) -> Option<Span> {
        let has_moved = self.unit != Unit::Character || self.from != self.to;
        let span = self.from.start.min(self.to.start)..self.from.end.max(self.to.end);
        Some(span).filter(|span| has_moved && !span.is_empty())
    }

    fn text(&mut self) -> String {
        let span = self.span();
        span.map_or(String::new(), |span| self.still.text(&span))
    }

    /// The text that stands still.
    pub(crate) fn pager(&mut self) -> Option<&mut Pager> {
        match &mut self.still {
            Still::Text(pager) => Some(pager),
            Still::Agent { .. } => None,
        }
    }

    /// The screen of the agent that stands still, and which cells of each of its rows are
    /// selected.
    pub(crate) fn agent(&mut self) -> Option<(&Screen, Vec<Range<usize>>)> {
        let span = self.span();
        let lines = match &self.still {
            Still::Agent { screen, above, .. } => {
                let top = above - screen.scrollback();
                top..top + usize::from(screen.size().0.get())
            }
            Still::Text(_) => return None,
        };
        let mut marks = Vec::new();
        for line in lines {
            marks.push(match &span {
                Some(span) if (span.start.line..=span.end.line).contains(&line) => {
                    marked(span, line, self.still.cells(line).len())
                }
                _ => 0..0,
            });
        }
        match &self.still {
            Still::Agent { screen, .. } => Some((screen, marks)),
            Still::Text(_) => None,
        }
    }

    /// How many rows a step goes down, or up, while the mouse is beyond an edge.
    fn step(&self) -> isize {
        let above = self.area.top().saturating_sub(self.pointer.y);
        let below = (self.pointer.y + 1).saturating_sub(self.area.bottom());
        let rows = |distance: u16| isize::try_from(distance.min(STEP_ROWS)).unwrap_or(1);
        rows(below) - rows(above)
    }
}

impl App {
    /// What text can be selected at `position`, with its area. Where the agent asked for
    /// the mouse, it selects on its own.
    fn selectable(&mut self, position: Position) -> Option<(Place, Rect, Still)> {
        let sign_in = self.sign_in.as_ref();
        if !self.clipboard.copies || (self.is_covered() && sign_in.is_none()) {
            return None;
        }
        let (area, place) = self.hits.text_at(position)?;
        if let Some(sign_in) = sign_in {
            // Nothing behind it can be selected.
            let still = Still::of_agent(sign_in.parser.screen());
            return (place == Place::SignIn).then_some((place, area, still));
        }
        if let Some(lead) = &self.lead {
            // It is over everything that can be selected elsewhere.
            let still = match place {
                Place::Agent if !lead.has_the_mouse() => Still::of_agent(lead.parser.screen()),
                Place::Changes => Still::Text(lead.notes.clone()),
                _ => return None,
            };
            return Some((place, area, still));
        }
        let still = match (place, &mut self.talk, &mut self.details) {
            (Place::Agent, Some(talk), _) if !talk.agent_has_the_mouse() => {
                Still::of_agent(talk.parser.screen())
            }
            (Place::Changes, Some(talk), _) => Still::Text(talk.changes.pager()?.clone()),
            (Place::Note, None, Some(details)) => {
                let note = details.note(self.clock);
                let doc = Doc::styled([(LineKind::Plain, &*note)]).broken(Breaks::BetweenWords);
                Still::Text(Pager::new(doc, false))
            }
            (Place::Text, None, Some(details)) => Still::Text(details.pager()?.clone()),
            _ => return None,
        };
        Some((place, area, still))
    }

    /// Begins to select at `position`, where the left button was pressed.
    pub(crate) fn begin_to_select(&mut self, position: Position) {
        let last = self.last_press.take();
        let Some(found) = self.selectable(position) else {
            return;
        };
        let now = self.clock;
        let again = last.filter(|&(place, at, _)| {
            place == position && now.duration_since(at).is_ok_and(|ago| ago < AGAIN)
        });
        let unit = match again {
            Some((.., Unit::Character)) => Unit::Word,
            Some((.., Unit::Word)) => Unit::Line,
            Some((.., Unit::Line)) | None => Unit::Character,
        };
        self.last_press = Some((position, now, unit));
        self.selection = Some(Selection::new(found, position, unit));
    }

    /// Ends the selection if `event` is a key, pasted text, or another size of the window.
    /// Returns whether that was all, as it is for `esc`.
    pub(crate) fn ends_selection(&mut self, event: &Event) -> bool {
        let is_key = matches!(event, Event::Key(key) if key.kind != KeyEventKind::Release);
        if !is_key && !matches!(event, Event::Paste(_) | Event::Resize(..)) {
            return false;
        }
        self.last_press = None;
        let had_one = self.selection.take().is_some();
        had_one && matches!(event, Event::Key(key) if key.code == KeyCode::Esc)
    }

    /// Does what the mouse does while the button is held since a press that can select.
    /// Returns whether that was all.
    pub(crate) fn select_with(&mut self, mouse: MouseEvent) -> bool {
        let Some(selection) = &mut self.selection else {
            return false;
        };
        match mouse.kind {
            MouseEventKind::Drag(MouseButton::Left) => {
                selection.pointer = Position::new(mouse.column, mouse.row);
                selection.to = selection.under_pointer();
                self.go_on_selecting();
            }
            MouseEventKind::Up(MouseButton::Left) => {
                let text = selection.text();
                self.selection = None;
                self.copy(&text);
            }
            MouseEventKind::ScrollUp => self.scroll_selection(-WHEEL_ROWS),
            MouseEventKind::ScrollDown => self.scroll_selection(WHEEL_ROWS),
            // The release was not reported, or another button is pressed.
            _ => {
                self.selection = None;
                return false;
            }
        }
        true
    }

    /// Moves the text if the mouse is beyond an edge and it is time for it.
    pub(crate) fn go_on_selecting(&mut self) {
        let now = self.clock;
        let Some(selection) = &mut self.selection else {
            return;
        };
        let is_early = selection
            .moved_at
            .is_some_and(|at| now.duration_since(at).is_ok_and(|ago| ago < STEP));
        let rows = selection.step();
        if rows != 0 && !is_early {
            selection.moved_at = Some(now);
            self.scroll_selection(rows);
        }
    }

    /// How long it is until [`Self::go_on_selecting`] has to be called, if it has to be.
    pub(crate) fn selects_again_in(&self) -> Option<Duration> {
        let selection = self.selection.as_ref();
        selection.filter(|it| it.step() != 0).map(|_| STEP)
    }

    /// Moves the text that stands still, and what is behind it, so that the user is at the
    /// same place after the release.
    fn scroll_selection(&mut self, rows: isize) {
        let Some(selection) = &mut self.selection else {
            return;
        };
        selection.still.scroll(rows);
        selection.to = selection.under_pointer();
        if let Some(lead) = &mut self.lead {
            return match selection.place {
                Place::Agent => scroll_back(lead.parser.screen_mut(), -rows),
                _ => lead.notes.scroll(rows),
            };
        }
        let pager = match (selection.place, &mut self.talk, &mut self.details) {
            (Place::Agent, Some(talk), _) => return talk.scroll_terminal(-rows),
            (Place::Changes, Some(talk), _) => talk.changes.pager(),
            (Place::Text, None, Some(details)) => details.pager(),
            _ => None,
        };
        if let Some(pager) = pager {
            pager.scroll(rows);
        }
    }

    /// Ends a selection whose area is not on the screen anymore, or is another one.
    pub(crate) fn settle_selection(&mut self) {
        let Some(selection) = &self.selection else {
            return;
        };
        let area = self.hits.text(selection.place);
        let is_covered = selection.place != Place::SignIn && self.is_covered();
        if area != Some(selection.area) || is_covered {
            self.selection = None;
        }
    }

    /// Sends `text` to the clipboard, and says so. The terminal does not tell whether it
    /// took it.
    pub(crate) fn copy(&mut self, text: &str) -> bool {
        let Some(lines) = self.clipboard.copy(text) else {
            return false;
        };
        let plural = if lines == 1 { "" } else { "s" };
        self.tell(Bottom::done(format!(
            "Sent {lines} line{plural} to the clipboard of your terminal."
        )));
        true
    }
}

#[cfg(test)]
mod tests;
