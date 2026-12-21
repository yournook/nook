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
        // The first and the last cell of the row, and its characters with their widths.
        let (line, from, widths) = match self {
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
                (row.line, row.from, widths)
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
                (line, 0, vec![1; len])
            }
        };
        if x < 0 || y < 0 {
            return empty(line, from);
        }
        let mut end = 0;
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
        if !self.clipboard.copies || self.is_covered() {
            return None;
        }
        // The empty column at each side belongs to the text.
        let is_in = |area: &Rect| {
            let x = area.x.saturating_sub(1);
            let width = area.width + 2;
            Rect { x, width, ..*area }.contains(position)
        };
        if let Some(talk) = &mut self.talk {
            let hits = self.hits.talk.as_ref()?;
            if hits.changes.is_some_and(|area| area.contains(position)) {
                let area = hits.changes_text.filter(is_in)?;
                let pager = talk.changes.pager()?.clone();
                return Some((Place::Changes, area, Still::Text(pager)));
            }
            let can = hits.screen.contains(position) && !talk.agent_has_the_mouse();
            let still = can.then(|| Still::of_agent(talk.parser.screen()))?;
            return Some((Place::Agent, hits.screen, still));
        }
        let hits = self.hits.dialog.as_ref()?;
        if let Some((area, note)) = hits.note.as_ref().filter(|(area, _)| is_in(area)) {
            let doc = Doc::styled([(LineKind::Plain, &**note)]).broken(Breaks::BetweenWords);
            return Some((Place::Note, *area, Still::Text(Pager::new(doc, false))));
        }
        let area = hits.body.filter(is_in)?;
        let pager = self.details.as_mut()?.pager()?.clone();
        Some((Place::Text, area, Still::Text(pager)))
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
        let (talk, dialog) = (self.hits.talk.as_ref(), self.hits.dialog.as_ref());
        let area = match selection.place {
            Place::Note => dialog.and_then(|hits| hits.note.as_ref().map(|(area, _)| *area)),
            Place::Text => dialog.and_then(|hits| hits.body),
            Place::Changes => talk.and_then(|hits| hits.changes_text),
            Place::Agent => talk.map(|hits| hits.screen),
        };
        if area != Some(selection.area) || self.is_covered() {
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
mod tests {
    use std::time::Duration;

    use base64::Engine as _;
    use base64::engine::general_purpose::STANDARD;
    use nook_core::protocol::{Response, SessionOutput};
    use nook_core::task::TaskState;
    use ratatui::crossterm::event::{
        Event, KeyCode, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
    };
    use ratatui::style::Modifier;
    use unicode_segmentation::UnicodeSegmentation;

    use crate::app::{App, Bottom};
    use crate::fixtures::{
        LANGUAGES, answer, app, changed, now, open, render, render_at, results, several_signals,
        talk_to, talking_like_the_design, task, tell, text, with_a_note,
    };
    use crate::reader::{Piece, Read};
    use crate::said::STAYS;
    use crate::session::{Command, What};
    use crate::text::width;
    use crate::theme::Scheme;

    const SIZE: (u16, u16) = (132, 40);
    const LEFT: MouseButton = MouseButton::Left;

    /// A task whose agent has printed `output` to its log.
    fn reading(output: &str) -> App {
        let overview = task(17, TaskState::Error, "agent: exit code 1", 60);
        let mut app = app(Scheme::Plain, vec![overview.clone()]);
        app.clipboard.copies = true;
        draw(&mut app);
        let read = |_: &_| [output.to_owned(), String::new()];
        open(&mut app, results(&overview), &read);
        // The log of the agent is the last one in the list.
        app.event(Event::Key(KeyCode::Char('G').into()));
        answer(&mut app, &read);
        draw(&mut app);
        app
    }

    /// A conversation whose agent has printed `output`.
    fn talking(output: &str) -> App {
        let mut overview = task(18, TaskState::Running, "the agent runs", 60);
        overview.interactive = true;
        let mut app = app(Scheme::Plain, vec![overview]);
        app.clipboard.copies = true;
        draw(&mut app);
        talk_to(&mut app, 18, SIZE, output.as_bytes());
        draw(&mut app);
        app
    }

    fn print(app: &mut App, output: &str) {
        let bytes = output.as_bytes().to_vec();
        tell(
            app,
            What::Message(Response::SessionOutput(SessionOutput { bytes })),
        );
    }

    fn draw(app: &mut App) -> String {
        text(&render(app, SIZE.0, SIZE.1))
    }

    /// Where `part` begins on the screen.
    fn place(app: &mut App, part: &str) -> (u16, u16) {
        let screen = draw(app);
        let found = screen.lines().zip(0..).find_map(|(line, y)| {
            let (before, _) = line.split_once(part)?;
            Some((u16::try_from(width(before)).unwrap(), y))
        });
        found.unwrap_or_else(|| panic!("{part:?} is not in\n{screen}"))
    }

    /// The last cell of `part` on the screen.
    fn end_of(app: &mut App, part: &str) -> (u16, u16) {
        let (x, y) = place(app, part);
        (x + u16::try_from(width(part)).unwrap() - 1, y)
    }

    fn mouse(app: &mut App, kind: MouseEventKind, (column, row): (u16, u16)) {
        app.event(Event::Mouse(MouseEvent {
            kind,
            column,
            row,
            modifiers: KeyModifiers::NONE,
        }));
    }

    fn click(app: &mut App, at: (u16, u16)) {
        mouse(app, MouseEventKind::Down(LEFT), at);
        mouse(app, MouseEventKind::Up(LEFT), at);
    }

    /// Presses the button at `from` and moves the mouse to `to`.
    fn hold(app: &mut App, from: (u16, u16), to: (u16, u16)) {
        mouse(app, MouseEventKind::Down(LEFT), from);
        mouse(app, MouseEventKind::Drag(LEFT), to);
    }

    fn drag(app: &mut App, from: (u16, u16), to: (u16, u16)) -> Option<String> {
        hold(app, from, to);
        mouse(app, MouseEventKind::Up(LEFT), to);
        copied(app)
    }

    /// The text that is sent to the clipboard, which is one sequence.
    fn copied(app: &mut App) -> Option<String> {
        let bytes = String::from_utf8(app.clipboard.take()?).unwrap();
        let data = bytes.strip_prefix("\x1b]52;c;").unwrap();
        let data = data.strip_suffix("\x1b\\").unwrap();
        Some(String::from_utf8(STANDARD.decode(data).unwrap()).unwrap())
    }

    #[test]
    fn a_drag_copies_the_text_once_when_the_button_is_released() {
        for mut app in [
            reading("first\nsecond line\nthorn\n"),
            talking("first\r\nsecond line\r\nthorn"),
        ] {
            let (from, to) = (place(&mut app, "rst"), end_of(&mut app, "tho"));
            hold(&mut app, from, to);
            draw(&mut app);
            assert_eq!(app.clipboard.take(), None, "the button is held");

            mouse(&mut app, MouseEventKind::Up(LEFT), to);

            let expected = format!(
                "\x1b]52;c;{}\x1b\\",
                STANDARD.encode("rst\nsecond line\ntho")
            );
            let sent = app.clipboard.take().unwrap();
            assert_eq!(String::from_utf8(sent).unwrap(), expected);
            let said = "Sent 3 lines to the clipboard of your terminal.";
            assert!(draw(&mut app).contains(said));
            assert_eq!(app.clipboard.take(), None);

            let backwards = drag(&mut app, to, from);
            assert_eq!(backwards.as_deref(), Some("rst\nsecond line\ntho"));
        }
    }

    #[test]
    fn what_is_said_about_a_copy_goes_away_without_a_key() {
        for mut app in [reading("first\n"), talking("first")] {
            let at =
                |app: &mut App, after| text(render_at(app, now() + after, SIZE).backend().buffer());
            let (from, to) = (place(&mut app, "first"), end_of(&mut app, "first"));
            assert_eq!(drag(&mut app, from, to).as_deref(), Some("first"));

            let said = "Sent 1 line to the clipboard of your terminal.";
            assert!(at(&mut app, Duration::ZERO).contains(said));
            let almost = STAYS.saturating_sub(Duration::from_millis(1));
            assert!(at(&mut app, almost).contains(said));
            let after = at(&mut app, STAYS);
            assert!(!after.contains(said), "{after}");
        }
    }

    #[test]
    fn a_diff_is_copied_without_what_is_drawn_around_it() {
        let (overview, _) = several_signals();
        let mut app = app(Scheme::Plain, vec![overview.clone()]);
        app.clipboard.copies = true;
        draw(&mut app);
        let patch = "@@ -1,2 +1,2 @@\n-\told(1)\n+\tnew(1)\n   end\n";
        let results = changed(results(&overview), &[], &[("a.rs", Some((1, 1)))]);
        open(&mut app, results, &|_| [patch.to_owned(), String::new()]);
        app.event(Event::Key(KeyCode::Char('G').into()));
        answer(&mut app, &|_| [patch.to_owned(), String::new()]);

        let (from, to) = (place(&mut app, "@@ -1,2"), end_of(&mut app, "  end"));
        let copied = drag(&mut app, from, to);

        assert_eq!(copied.as_deref(), Some(patch.trim_end()));
    }

    #[test]
    fn blanks_at_the_end_of_a_line_are_copied_but_no_carriage_return() {
        let half = "a".repeat(4095);
        let output = format!("from\r\nblank \t\n{half} b\nuntil\n");
        let mut app = reading(&output);
        for key in ['l', 'g'] {
            app.event(Event::Key(KeyCode::Char(key).into()));
        }
        let from = place(&mut app, "from");
        mouse(&mut app, MouseEventKind::Down(LEFT), from);
        for _ in 0..40 {
            mouse(&mut app, MouseEventKind::ScrollDown, from);
        }
        let to = end_of(&mut app, "until");
        mouse(&mut app, MouseEventKind::Drag(LEFT), to);
        mouse(&mut app, MouseEventKind::Up(LEFT), to);

        let expected = format!("from\nblank \t\n{half} b\nuntil");
        assert_eq!(copied(&mut app), Some(expected));
    }

    #[test]
    fn the_reason_above_the_text_can_be_copied() {
        let overview = task(18, TaskState::NeedsReview, "a reason", 60);
        let (_, results) = several_signals();
        let mut app = app(Scheme::Plain, vec![overview]);
        app.clipboard.copies = true;
        draw(&mut app);
        open(&mut app, results, &|_| ["x\n".to_owned(), String::new()]);
        draw(&mut app);
        let (area, note) = app.hits.dialog.as_ref().unwrap().note.clone().unwrap();

        let copied = drag(&mut app, (area.x, area.y), (area.right(), area.bottom()));

        assert_eq!(copied, Some(note));
    }

    #[test]
    fn a_line_that_is_only_wrapped_has_no_break_and_a_triple_click_takes_all_of_it() {
        let long: Vec<String> = (0..60).map(|number| format!("word{number}")).collect();
        let long = long.join(" ");
        for mut app in [
            reading(&format!("before\n{long}\nafter\n")),
            talking(&format!("before\r\n{long}\r\nafter")),
        ] {
            let (from, to) = (place(&mut app, "before"), end_of(&mut app, "after"));
            assert!(to.1 - from.1 > 3, "it is wrapped");
            let expected = format!("before\n{long}\nafter");
            assert_eq!(drag(&mut app, from, to), Some(expected));
            // In the last row of the line.
            let (from, to) = (place(&mut app, "ord58"), end_of(&mut app, "word59"));
            assert!(from.1 > place(&mut app, "word0").1 + 1);
            assert_eq!(drag(&mut app, from, to).as_deref(), Some("ord58 word59"));

            let at = place(&mut app, "word30");
            for _ in 0..3 {
                click(&mut app, at);
            }
            let sent = String::from_utf8(app.clipboard.take().unwrap()).unwrap();
            let last = sent.rsplit("\x1b]52;c;").next().unwrap();
            assert_eq!(last, format!("{}\x1b\\", STANDARD.encode(&long)));
        }
    }

    #[test]
    fn a_selection_over_a_break_between_words_copies_the_text_as_it_was_written() {
        let (overview, results) = with_a_note();
        let note = results.details.agent_runs[0].note.as_ref().unwrap();
        let written = note.text.clone();
        let mut app = app(Scheme::Plain, vec![overview]);
        app.clipboard.copies = true;
        draw(&mut app);
        open(&mut app, results, &|_| ["x\n".to_owned(), String::new()]);
        let screen = draw(&mut app);
        let body = app.hits.dialog.as_ref().unwrap().body.unwrap();
        let row = |y: u16| -> String {
            let line = screen.lines().nth(usize::from(y)).unwrap();
            let shown = line.chars().skip(usize::from(body.x));
            shown.take(usize::from(body.width)).collect()
        };
        let (x, y) = place(&mut app, "If the server");
        let (first, second) = (row(y), row(y + 1));
        let (first, second) = (first.trim_end(), second.trim_end());
        assert!(!second.starts_with(' '), "{second:?}");
        let both = format!("{first} {second}");
        assert!(written.contains(&both), "{both:?} is not in {written:?}");

        let end = u16::try_from(width(second)).unwrap() - 1;
        let over = drag(&mut app, (x, y), (body.x + end, y + 1));
        assert_eq!(over, Some(both));
        // From the end of the first row on, beyond what is drawn of it.
        let last = second.split(' ').next().unwrap();
        let after = (body.x + body.width - 1, y);
        let to = (body.x + u16::try_from(width(last)).unwrap() - 1, y + 1);
        let over = drag(&mut app, after, to);
        assert_eq!(over.as_deref().map(str::trim_start), Some(last));

        let at = (body.x, y + 1);
        click(&mut app, at);
        click(&mut app, at);
        assert_eq!(copied(&mut app).as_deref(), Some(last));
        click(&mut app, at);
        let paragraph = written
            .lines()
            .find(|line| line.starts_with("If the"))
            .unwrap();
        assert_eq!(copied(&mut app).as_deref(), Some(paragraph));
    }

    #[test]
    fn a_double_click_takes_a_word_also_over_the_end_of_a_row() {
        let columns = {
            let app = talking("");
            usize::from(app.hits.talk.as_ref().unwrap().screen.width)
        };
        let fill = "x ".repeat(columns / 2 - 2);
        let output = format!("see (src/main.rs:12) 「読む」\r\n{fill}wrapped-word 検索 end");
        let mut app = talking(&output);
        for (part, word) in [
            ("main", "src/main.rs"),
            ("wra", "wrapped-word"),
            ("rd 検", "wrapped-word"),
            ("検索", "検索"),
            ("む", "読む"),
            ("(", "("),
        ] {
            let at = place(&mut app, part);
            app.clock += Duration::from_secs(1);
            click(&mut app, at);
            assert_eq!(copied(&mut app), None, "one click copies nothing");
            click(&mut app, at);
            assert_eq!(copied(&mut app).as_deref(), Some(word), "{part}");
        }

        // Too late for a double click.
        let at = place(&mut app, "end");
        click(&mut app, at);
        app.clock += super::AGAIN;
        click(&mut app, at);
        assert_eq!(copied(&mut app), None);
    }

    #[test]
    fn no_character_is_cut_wherever_a_drag_begins_and_ends() {
        for (language, line) in LANGUAGES {
            let all: Vec<&str> = line.graphemes(true).collect();
            for mut app in [reading(&format!("{line}\n")), talking(line)] {
                let start = place(&mut app, all[0]);
                let end = u16::try_from(width(line)).unwrap().min(40);
                for from in 0..end {
                    for to in (0..end).step_by(3).filter(|to| *to != from) {
                        let at = |x| (start.0 + x, start.1);
                        let Some(copied) = drag(&mut app, at(from), at(to)) else {
                            continue;
                        };
                        let parts: Vec<&str> = copied.graphemes(true).collect();
                        let is_whole = all.windows(parts.len()).any(|part| part == parts);
                        assert!(is_whole, "{language}: {copied:?} from {from} to {to}");
                    }
                }
                let copied = drag(&mut app, start, (SIZE.0 - 1, SIZE.1 - 1));
                assert_eq!(copied.as_deref(), Some(line), "{language}");
            }
        }
    }

    #[test]
    fn a_drag_beyond_an_edge_scrolls_and_all_of_it_is_copied() {
        let lines: Vec<String> = (1..=200).map(|line| format!("line {line:03}")).collect();
        let mut log = reading(&format!("{}\n", lines.join("\n")));
        let mut agent = talking(&lines.join("\r\n"));
        // Up through what has scrolled away, and down through the log.
        for (app, first, beyond) in [
            (&mut log, "line 00", SIZE.1 - 1),
            (&mut agent, "line 200", 0),
        ] {
            if app.details.is_some() {
                app.event(Event::Key(KeyCode::Char('l').into()));
                app.event(Event::Key(KeyCode::Char('g').into()));
            }
            let from = place(app, first);
            hold(app, from, (from.0, beyond));
            assert!(app.selects_again_in().is_some());
            let start = app.clock;
            for step in 1..=100 {
                // Each drawing sets the clock of the app.
                app.clock = start + super::STEP * step;
                app.go_on_selecting();
                draw(app);
            }
            assert_eq!(app.clipboard.take(), None);
            let end = if beyond == 0 { from.0 } else { from.0 + 20 };
            mouse(app, MouseEventKind::Drag(LEFT), (end, beyond));
            mouse(app, MouseEventKind::Up(LEFT), (end, beyond));

            let copied = copied(app).unwrap();
            assert!(copied.starts_with("line 001\nline 002\n"), "{copied}");
            let whole: Vec<&str> = copied.lines().filter(|line| line.len() == 8).collect();
            assert!(whole.len() >= 199, "{copied}");
            assert!(
                whole
                    .iter()
                    .zip(&lines)
                    .all(|(copied, line)| copied == line)
            );
            assert_eq!(app.selects_again_in(), None);
        }
    }

    /// Where the cells are that are selected, without color.
    fn marked_cells(app: &mut App) -> Vec<(u16, u16)> {
        let buffer = render(app, SIZE.0, SIZE.1);
        let marked = Modifier::REVERSED | Modifier::UNDERLINED;
        let cells = buffer.area.positions();
        let cells = cells.filter(|at| buffer[*at].modifier.contains(marked));
        cells.map(|at| (at.x, at.y)).collect()
    }

    #[test]
    fn the_wheel_scrolls_while_the_button_is_held_and_the_place_stays_after_the_release() {
        let lines: Vec<String> = (1..=200).map(|line| format!("line {line:03}")).collect();
        let mut agent = talking(&lines.join("\r\n"));
        let at = place(&mut agent, "line 190");
        let pointer = (at.0 + 3, at.1);
        hold(&mut agent, at, pointer);
        for _ in 0..3 {
            mouse(&mut agent, MouseEventKind::ScrollUp, pointer);
        }
        mouse(&mut agent, MouseEventKind::ScrollDown, pointer);
        // The text has moved down by 6 rows below the pointer.
        let first = place(&mut agent, "line 184");
        assert_eq!(first, at);
        let marked = marked_cells(&mut agent);
        assert_eq!(marked.first(), Some(&pointer));
        assert_eq!(marked.last(), Some(&(at.0, at.1 + 6)));
        mouse(&mut agent, MouseEventKind::Up(LEFT), pointer);
        let expected = format!("{}\nl", &lines[183..189].join("\n")[3..]);
        assert_eq!(copied(&mut agent), Some(expected));
        assert_eq!(place(&mut agent, "line 184"), at);
        assert_eq!(marked_cells(&mut agent), []);

        let mut app = talking_like_the_design(Scheme::Plain, SIZE);
        app.clipboard.copies = true;
        draw(&mut app);
        let (from, to) = (
            place(&mut app, "## Failed"),
            end_of(&mut app, "15 minutes."),
        );
        hold(&mut app, from, to);
        mouse(&mut app, MouseEventKind::ScrollDown, to);
        draw(&mut app);
        mouse(&mut app, MouseEventKind::ScrollUp, to);
        mouse(&mut app, MouseEventKind::ScrollDown, to);
        let held = draw(&mut app);
        mouse(&mut app, MouseEventKind::Up(LEFT), to);
        let copied = copied(&mut app).unwrap();
        assert!(
            copied.starts_with("## Failed logins\n \n+After 5 failed"),
            "{copied}"
        );
        assert!(
            copied.contains("the address is refused\n+for 15 minutes.\n"),
            "{copied}"
        );
        assert!(!held.contains("## Failed"), "{held}");
        assert!(
            !draw(&mut app).contains("## Failed"),
            "it does not jump back"
        );
    }

    #[test]
    fn the_text_moves_faster_the_further_away_the_pointer_is_but_only_once_in_a_while() {
        let lines: Vec<String> = (1..=200).map(|line| format!("line {line:03}")).collect();
        let mut app = reading(&lines.join("\n"));
        for key in ['l', 'g'] {
            app.event(Event::Key(KeyCode::Char(key).into()));
        }
        let from = place(&mut app, "line 001");
        let bottom = app.hits.dialog.as_ref().unwrap().body.unwrap().bottom();
        let top = |app: &mut App| {
            app.selection
                .as_mut()
                .unwrap()
                .still
                .under((0, 0), (80, 20))
        };
        hold(&mut app, from, (from.0, bottom));
        assert_eq!(top(&mut app).start.line, 1);
        app.clock += super::STEP / 2;
        app.go_on_selecting();
        assert_eq!(top(&mut app).start.line, 1, "it is too early");
        app.clock += super::STEP / 2;
        app.go_on_selecting();
        assert_eq!(top(&mut app).start.line, 2);
        app.clock += super::STEP;
        mouse(&mut app, MouseEventKind::Drag(LEFT), (from.0, bottom + 2));
        assert_eq!(top(&mut app).start.line, 5);
        // Back in the text, nothing moves.
        mouse(&mut app, MouseEventKind::Drag(LEFT), (from.0, bottom - 1));
        app.clock += super::STEP;
        app.go_on_selecting();
        assert_eq!(top(&mut app).start.line, 5);
        assert_eq!(app.selects_again_in(), None);
    }

    #[test]
    fn a_press_in_the_empty_column_beside_the_text_selects_and_one_further_out_does_not() {
        let mut app = reading("some text\n");
        let from = place(&mut app, "some");
        let body = app.hits.dialog.as_ref().unwrap().body.unwrap();
        for (x, can) in [
            (body.x - 2, false),
            (body.x - 1, true),
            (body.right(), true),
            (body.right() + 1, false),
        ] {
            // To the other side of the text.
            let to = if x < from.0 { body.right() } else { body.x };
            let copied = drag(&mut app, (x, from.1), (to, from.1));
            assert_eq!(copied.as_deref(), can.then_some("some text"), "{x}");
        }
    }

    #[test]
    fn what_is_copied_is_what_was_shown_although_the_text_changes_meanwhile() {
        let mut app = talking("one\r\ntwo\r\nthree");
        let (from, to) = (place(&mut app, "one"), end_of(&mut app, "three"));
        hold(&mut app, from, to);
        let shown = draw(&mut app);
        print(
            &mut app,
            &format!("\x1b[2J\x1b[H{}", "other\r\n".repeat(100)),
        );
        assert!(draw(&mut app).contains("two"), "{shown}");
        mouse(&mut app, MouseEventKind::Up(LEFT), to);
        assert_eq!(copied(&mut app).as_deref(), Some("one\ntwo\nthree"));
        assert!(!draw(&mut app).contains("two"));

        let mut app = reading("one\ntwo\nthree\n");
        let (from, to) = (place(&mut app, "one"), end_of(&mut app, "three"));
        hold(&mut app, from, to);
        let reading = app.wanted().unwrap().reading;
        let piece = |text: &str| Piece {
            restarts: true,
            bytes: text.as_bytes().to_vec(),
        };
        let text = Ok([piece("another\nlog\n"), piece("")]);
        app.read(Read::Text { reading, text });
        assert!(draw(&mut app).contains("two"));
        mouse(&mut app, MouseEventKind::Up(LEFT), to);
        assert_eq!(copied(&mut app).as_deref(), Some("one\ntwo\nthree"));
        assert!(draw(&mut app).contains("another"));
    }

    #[test]
    fn an_agent_that_asked_for_the_mouse_gets_the_drag() {
        let mut app = talking("some text\x1b[?1002h\x1b[?1006h");
        let (from, to) = (place(&mut app, "some"), end_of(&mut app, "text"));

        assert_eq!(drag(&mut app, from, to), None);

        let typed: Vec<u8> = app
            .to_session
            .drain(..)
            .filter_map(|command| match command {
                Command::Type(bytes) => Some(bytes),
                _ => None,
            })
            .flatten()
            .collect();
        let typed = String::from_utf8(typed).unwrap();
        assert_eq!(typed, "\x1b[<0;1;1M\x1b[<32;9;1M\x1b[<0;9;1m");
    }

    #[test]
    fn an_agent_writes_the_clipboard_only_once_after_the_mouse_was_released_in_it() {
        let write = |text: &str| format!("\x1b]52;c;{}\x07", STANDARD.encode(text));
        let mut app = talking("some text\x1b[?1002h\x1b[?1006h");
        let (from, to) = (place(&mut app, "some"), end_of(&mut app, "text"));

        print(&mut app, &write("without any input"));
        app.event(Event::Key(KeyCode::Char('y').into()));
        print(&mut app, &write("after a key"));
        hold(&mut app, from, to);
        print(&mut app, &write("while the button is held"));
        assert_eq!(app.clipboard.take(), None);

        mouse(&mut app, MouseEventKind::Up(LEFT), to);
        print(&mut app, "\x1b]52;c;?\x07");
        assert_eq!(app.clipboard.take(), None, "it may not read the clipboard");
        assert!(app.to_session.iter().all(|command| {
            !matches!(command, Command::Type(bytes) if bytes.windows(3).any(|it| it == b"]52"))
        }));
        let both = [write("a\x1b]0;x\x07b\nc"), write("second")].concat();
        print(&mut app, &both);
        assert_eq!(copied(&mut app).as_deref(), Some("ab\nc"));
        assert!(draw(&mut app).contains("Sent 2 lines to the clipboard"));
        print(&mut app, &write("third"));
        assert_eq!(app.clipboard.take(), None, "once for each release");

        click(&mut app, to);
        app.event(Event::Key(KeyCode::Char('y').into()));
        print(&mut app, &write("after the mouse and then a key"));
        click(&mut app, to);
        app.clock += Duration::from_secs(1);
        print(&mut app, &write("too late"));
        assert_eq!(app.clipboard.take(), None);
    }

    #[test]
    fn nothing_is_selected_or_copied_if_it_is_turned_off() {
        let mut app = reading("some text\n");
        app.clipboard.copies = false;
        let (from, to) = (place(&mut app, "some"), end_of(&mut app, "text"));
        click(&mut app, from);
        let before = draw(&mut app);
        hold(&mut app, from, to);
        assert!(app.selection.is_none());
        assert_eq!(draw(&mut app), before);
        mouse(&mut app, MouseEventKind::Up(LEFT), to);
        assert_eq!(app.clipboard.take(), None);

        let mut app = talking("some text\x1b[?1000h\x1b[?1006h");
        app.clipboard.copies = false;
        let at = place(&mut app, "some");
        click(&mut app, at);
        print(&mut app, "\x1b]52;c;YWI=\x07");
        assert_eq!(app.clipboard.take(), None);
        assert_eq!(app.bottom, Bottom::Keys);
    }

    #[test]
    fn esc_ends_a_selection_and_copies_nothing() {
        let mut app = reading("some text\n");
        let (from, to) = (place(&mut app, "some"), end_of(&mut app, "text"));
        hold(&mut app, from, to);
        app.event(Event::Key(KeyCode::Esc.into()));
        assert!(app.details.is_some(), "the details stay open");
        mouse(&mut app, MouseEventKind::Up(LEFT), to);
        assert_eq!(app.clipboard.take(), None);

        // Neither does one whose text is somewhere else now.
        hold(&mut app, from, to);
        render(&mut app, 100, 30);
        assert!(app.selection.is_none());
        draw(&mut app);

        // Any other key does what it always does.
        hold(&mut app, from, to);
        app.event(Event::Key(KeyCode::Char('?').into()));
        assert!(app.help.is_some() && app.selection.is_none());
    }

    #[test]
    fn a_selection_stays_in_the_area_where_it_began() {
        let mut app = reading("some text\n");
        let from = end_of(&mut app, "some");
        assert_eq!(drag(&mut app, from, (0, from.1)).as_deref(), Some("some"));
    }
}
