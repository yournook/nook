//! The terminal of a program that runs somewhere else. It draws what the program printed, and says
//! what the program should get for the keys, the input method, a paste, and the mouse.

use std::num::NonZeroU16;
use std::ops::Range;
use std::time::{Duration, Instant};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use gpui::{
    App, Bounds, ClipboardItem, Context, CursorStyle, ElementInputHandler, EntityInputHandler,
    EventEmitter, FocusHandle, Focusable, FontWeight, Hsla, KeyBinding, KeyDownEvent, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, Render, ScrollEvent, ShapedLine,
    SharedString, Size, TextAlign, TextRun, UTF16Selection, UnderlineStyle, Window, canvas, div,
    fill, outline, point, prelude::*, px, size,
};
use nook_app_model::nook_client::ui_settings::Setting;
use nook_app_model::nook_protocol::terminal::TerminalSize;
use nook_app_model::nook_protocol::text::plain;
use nook_words::say;
use vt100::{Callbacks, MouseProtocolMode, Parser, Screen};

use super::buffer::{from_utf16, word_at};
use super::field::{Copy, Paste, SelectAll};
use super::fonts;
use super::theme::{ActiveTheme as _, Theme};
use crate::settings::is_on;

pub mod encode;
mod palette;

use encode::Mouse;
use palette::{color, readable};

pub const CONTEXT: &str = "Terminal";
const SIZE: Pixels = px(12.5);
/// As high as a character of the font, so that the lines of a box meet.
const ROW: Pixels = px(16.5);
const SCROLLBACK: usize = 5000;
/// What the program writes to the clipboard this soon after the button of the mouse was released in
/// its screen is what the person has selected there.
const COPIES_WITHIN: Duration = Duration::from_secs(1);

#[must_use]
pub fn bindings() -> Vec<KeyBinding> {
    vec![
        KeyBinding::new("cmd-c", Copy, Some(CONTEXT)),
        KeyBinding::new("cmd-v", Paste, Some(CONTEXT)),
        KeyBinding::new("cmd-a", SelectAll, Some(CONTEXT)),
    ]
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TerminalEvent {
    /// The program should get this.
    Typed(Vec<u8>),
    /// There is room for this many characters now.
    Resized(TerminalSize),
    /// `ctrl+g`, the only key that is not for the program.
    Leaves,
}

/// What the parser does not keep itself.
#[derive(Default)]
struct Heard {
    copied: Option<String>,
    /// How many rows are gone from the top of what can be scrolled to.
    gone: usize,
}

impl Callbacks for Heard {
    /// Keeps the first text. `targets` can name only another buffer than the clipboard. A request to
    /// read the clipboard gets no answer.
    fn copy_to_clipboard(&mut self, _: &mut Screen, targets: &[u8], data: &[u8]) {
        if self.copied.is_none()
            && (targets.is_empty() || targets.contains(&b'c'))
            && let Ok(bytes) = STANDARD.decode(data)
        {
            self.copied = String::from_utf8(bytes).ok();
        }
    }

    fn on_scroll(&mut self, _: vt100::capture::RowContents<'_>, is_alternate: bool) {
        self.gone += usize::from(!is_alternate);
    }
}

/// A place between two cells. The row is counted from the first one that the program printed, so it
/// stays the same while more is printed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Place {
    row: usize,
    column: u16,
}

#[derive(Clone, Copy, Debug)]
struct Selection {
    anchor: Place,
    head: Place,
}

impl Selection {
    /// The columns of the row that are selected.
    fn of(&self, row: usize) -> Range<u16> {
        let (start, end) = (self.anchor.min(self.head), self.anchor.max(self.head));
        if !(start.row..=end.row).contains(&row) {
            return 0..0;
        }
        let from = if row == start.row { start.column } else { 0 };
        let to = if row == end.row { end.column } else { u16::MAX };
        from..to
    }
}

pub struct Terminal {
    parser: Parser<Heard>,
    focus: FocusHandle,
    /// How much room there is, which is not always what the program has.
    room: Option<TerminalSize>,
    /// What the input method has not finished.
    composed: String,
    selection: Option<Selection>,
    is_dragging: bool,
    released_at: Option<Instant>,
    /// Of the wheel, less than a row.
    rest: f32,
    origin: Point<Pixels>,
    cell: Pixels,
}

impl EventEmitter<TerminalEvent> for Terminal {}

fn empty() -> Parser<Heard> {
    let TerminalSize { rows, cols } = TerminalSize::DEFAULT;
    Parser::new_with_callbacks(rows, cols, SCROLLBACK, Heard::default())
}

impl Terminal {
    #[must_use]
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            parser: empty(),
            focus: cx.focus_handle(),
            room: None,
            composed: String::new(),
            selection: None,
            is_dragging: false,
            released_at: None,
            rest: 0.,
            origin: Point::default(),
            cell: px(7.5),
        }
    }

    /// `None` before it was drawn.
    #[must_use]
    pub fn room(&self) -> Option<TerminalSize> {
        self.room
    }

    pub fn print(&mut self, bytes: &[u8], cx: &mut Context<Self>) {
        self.parser.process(bytes);
        let copied = self.parser.callbacks_mut().copied.take();
        let may_copy = self
            .released_at
            .is_some_and(|at| at.elapsed() < COPIES_WITHIN);
        if let Some(text) = copied.filter(|_| may_copy && is_on(Setting::Copy, cx)) {
            self.released_at = None;
            cx.write_to_clipboard(ClipboardItem::new_string(plain(&text)));
        }
        cx.notify();
    }

    /// The program draws for this size now.
    pub fn set_size(&mut self, size: TerminalSize, cx: &mut Context<Self>) {
        self.parser.set_size(size.rows, size.cols);
        cx.notify();
    }

    /// All that the program printed comes again.
    pub fn clear(&mut self, cx: &mut Context<Self>) {
        self.parser = empty();
        self.selection = None;
        cx.notify();
    }

    /// Back in what was printed, or forth.
    pub fn scroll_by(&mut self, rows: isize, cx: &mut Context<Self>) {
        let screen = self.parser.screen_mut();
        // The screen stops at the first row that it has.
        screen.set_scrollback(screen.scrollback().saturating_add_signed(rows));
        cx.notify();
    }

    fn send(&mut self, bytes: Vec<u8>, cx: &mut Context<Self>) {
        self.parser.screen_mut().set_scrollback(0);
        self.selection = None;
        cx.emit(TerminalEvent::Typed(bytes));
        cx.notify();
    }

    fn key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        if !self.composed.is_empty() {
            return;
        }
        if keystroke.key == "g" && keystroke.modifiers == gpui::Modifiers::control() {
            cx.emit(TerminalEvent::Leaves);
        } else if let Some(bytes) = encode::key(keystroke, self.parser.screen()) {
            self.send(bytes, cx);
        } else {
            return;
        }
        cx.stop_propagation();
    }

    fn paste(&mut self, _: &Paste, _: &mut Window, cx: &mut Context<Self>) {
        let text = cx.read_from_clipboard().and_then(|item| item.text());
        if let Some(text) = text.filter(|text| !text.is_empty()) {
            let bytes = encode::paste(&text, self.parser.screen());
            self.send(bytes, cx);
        }
    }

    /// The first row that is visible.
    fn top(&self) -> usize {
        let screen = self.parser.screen();
        self.parser.callbacks().gone + screen.scrollback_len() - screen.scrollback()
    }

    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a float is saturated when it becomes an integer"
    )]
    fn cell_at(&self, at: Point<Pixels>, part: f32) -> (u16, u16) {
        let (rows, columns) = self.parser.screen().size();
        let at = at - self.origin;
        let column = (at.x / self.cell + part).max(0.) as u16;
        let row = (at.y / ROW).max(0.) as u16;
        (column.min(columns.get()), row.min(rows.get() - 1))
    }

    fn place_at(&self, at: Point<Pixels>) -> Place {
        let (column, row) = self.cell_at(at, 0.5);
        Place {
            row: self.top() + usize::from(row),
            column,
        }
    }

    /// Returns whether the program takes the mouse.
    fn tell_mouse(
        &mut self,
        event: Mouse,
        modifiers: gpui::Modifiers,
        at: Point<Pixels>,
        cx: &mut Context<Self>,
    ) -> bool {
        let screen = self.parser.screen();
        // With shift, the person selects as if the program did not want it.
        if modifiers.shift || screen.mouse_protocol_mode() == MouseProtocolMode::None {
            return false;
        }
        let (column, row) = self.cell_at(at, 0.);
        let cell = (column.min(screen.size().1.get() - 1), row);
        if let Some(bytes) = encode::mouse(event, modifiers, cell, screen) {
            cx.emit(TerminalEvent::Typed(bytes));
        }
        true
    }

    fn mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        cx.notify();
        if self.tell_mouse(
            Mouse::Down(event.button),
            event.modifiers,
            event.position,
            cx,
        ) {
            self.is_dragging = event.button == MouseButton::Left;
            self.selection = None;
            return;
        }
        if event.button != MouseButton::Left {
            return;
        }
        let place = self.place_at(event.position);
        let selected = match event.click_count {
            1 => {
                self.is_dragging = true;
                let anchor = self.selection.filter(|_| event.modifiers.shift);
                (anchor.map_or(place, |it| it.anchor), place)
            }
            2 => self.word_at(event.position),
            _ => (
                Place { column: 0, ..place },
                Place {
                    column: u16::MAX,
                    ..place
                },
            ),
        };
        self.selection = Some(Selection {
            anchor: selected.0,
            head: selected.1,
        });
    }

    fn drag_to(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        let drag = Mouse::Drag(MouseButton::Left);
        if self.tell_mouse(drag, event.modifiers, event.position, cx) {
            return;
        }
        let rows = f32::from(self.parser.screen().size().0.get());
        if event.position.y < self.origin.y {
            self.scroll_by(1, cx);
        } else if event.position.y > self.origin.y + ROW * rows {
            self.scroll_by(-1, cx);
        }
        let head = self.place_at(event.position);
        if let Some(selection) = &mut self.selection {
            selection.head = head;
        }
        cx.notify();
    }

    fn mouse_up(&mut self, event: &MouseUpEvent, cx: &mut Context<Self>) {
        self.is_dragging = false;
        if self.tell_mouse(Mouse::Up(event.button), event.modifiers, event.position, cx) {
            self.released_at = Some(Instant::now());
        }
        cx.notify();
    }

    fn wheel(&mut self, event: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        self.rest += event.delta.pixel_delta(ROW).y / ROW;
        #[expect(clippy::cast_possible_truncation, reason = "no wheel turns that fast")]
        let rows = self.rest.trunc() as isize;
        self.rest = self.rest.fract();
        let turned = if rows > 0 {
            Mouse::WheelUp
        } else {
            Mouse::WheelDown
        };
        for _ in 0..rows.unsigned_abs() {
            if !self.tell_mouse(turned, event.modifiers, event.position, cx) {
                return self.scroll_by(rows, cx);
            }
        }
    }

    fn word_at(&self, at: Point<Pixels>) -> (Place, Place) {
        let (column, row) = self.cell_at(at, 0.);
        let screen = self.parser.screen();
        let (mut text, mut starts) = (String::new(), Vec::new());
        for at in 0..screen.size().1.get() {
            let cell = screen
                .cell(row, at)
                .filter(|cell| !cell.is_wide_continuation());
            if let Some(cell) = cell {
                starts.push((text.len(), at));
                text.push_str(if cell.has_contents() {
                    cell.contents()
                } else {
                    " "
                });
            }
        }
        let offset = starts
            .iter()
            .rev()
            .find(|(_, at)| *at <= column)
            .map_or(0, |it| it.0);
        let word = word_at(&text, offset);
        let column_of = |offset: usize| {
            let found = starts.iter().find(|(start, _)| *start >= offset);
            found.map_or(u16::MAX, |(_, column)| *column)
        };
        let row = self.top() + usize::from(row);
        let place = |offset| Place {
            row,
            column: column_of(offset),
        };
        (place(word.start), place(word.end))
    }

    /// The selected text, also of rows that are not visible. A line that the terminal broke is one.
    fn selected(&mut self) -> Option<String> {
        let selection = self.selection.filter(|it| it.anchor != it.head)?;
        let first = selection.anchor.min(selection.head).row;
        let last = selection.anchor.max(selection.head).row;
        let gone = self.parser.callbacks().gone;
        let screen = self.parser.screen_mut();
        let before = screen.scrollback();
        let (rows, columns) = screen.size();
        let length = screen.scrollback_len();
        let mut text = String::new();
        for row in first.max(gone)..=last {
            let at = row - gone;
            screen.set_scrollback(length.saturating_sub(at));
            let Ok(shown) = u16::try_from(at.saturating_sub(length)) else {
                break;
            };
            if shown >= rows.get() {
                break;
            }
            let of_row = selection.of(row);
            let mut line = String::new();
            for column in of_row.start..of_row.end.min(columns.get()) {
                let Some(cell) = screen
                    .cell(shown, column)
                    .filter(|it| !it.is_wide_continuation())
                else {
                    continue;
                };
                line.push_str(if cell.has_contents() {
                    cell.contents()
                } else {
                    " "
                });
            }
            if screen.row_wrapped(shown) && row != last {
                text.push_str(&line);
            } else {
                text.push_str(line.trim_end());
                if row != last {
                    text.push('\n');
                }
            }
        }
        screen.set_scrollback(before);
        Some(plain(&text)).filter(|text| !text.trim().is_empty())
    }

    fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = self.selected() {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    fn select_all(&mut self, _: &SelectAll, _: &mut Window, cx: &mut Context<Self>) {
        let screen = self.parser.screen();
        let gone = self.parser.callbacks().gone;
        let last = gone + screen.scrollback_len() + usize::from(screen.size().0.get()) - 1;
        self.selection = Some(Selection {
            anchor: Place {
                row: gone,
                column: 0,
            },
            head: Place {
                row: last,
                column: u16::MAX,
            },
        });
        cx.notify();
    }

    /// Takes the room that there is. Called before each frame.
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a float is saturated when it becomes an integer"
    )]
    fn measure(&mut self, bounds: Bounds<Pixels>, cell: Pixels, cx: &mut Context<Self>) {
        (self.origin, self.cell) = (bounds.origin, cell);
        let count = |room: Pixels, each: Pixels| NonZeroU16::new((room / each) as u16);
        let (rows, cols) = (
            count(bounds.size.height, ROW),
            count(bounds.size.width, cell),
        );
        let room = rows
            .zip(cols)
            .map(|(rows, cols)| TerminalSize { rows, cols });
        if let Some(room) = room.filter(|room| self.room != Some(*room)) {
            self.room = Some(room);
            cx.emit(TerminalEvent::Resized(room));
        }
    }

    fn draw(&self, bounds: Bounds<Pixels>, ground: Hsla, window: &Window, theme: &Theme) -> Drawn {
        let screen = self.parser.screen();
        let (rows, _) = screen.size();
        let mut drawn = Drawn::default();
        let is_focused = self.focus.is_focused(window);
        for row in 0..rows.get() {
            let y = bounds.origin.y + ROW * f32::from(row);
            if y >= bounds.bottom() {
                break;
            }
            let selected = self
                .selection
                .map(|it| it.of(self.top() + usize::from(row)));
            self.draw_row(
                row,
                y,
                selected.unwrap_or(0..0),
                (ground, theme, window),
                &mut drawn,
            );
        }
        let (row, column) = screen.cursor_position();
        let at = bounds.origin + point(self.cell * f32::from(column), ROW * f32::from(row));
        if !self.composed.is_empty() {
            let text = SharedString::from(self.composed.clone());
            let underline = Some(UnderlineStyle {
                thickness: px(1.),
                color: Some(theme.ink),
                wavy: false,
            });
            let run = TextRun {
                underline,
                ..run_of(text.len(), theme.ink, FontWeight::NORMAL)
            };
            let line = window.text_system().shape_line(text, SIZE, &[run], None);
            drawn.over = Some((Bounds::new(at, size(line.width(), ROW)), line));
        } else if screen.scrollback() == 0 && !screen.hide_cursor() {
            let is_wide = screen.cell(row, column).is_some_and(vt100::Cell::is_wide);
            let width = self.cell * if is_wide { 2. } else { 1. };
            drawn.cursor = Some((Bounds::new(at, size(width, ROW)), is_focused));
        }
        drawn
    }

    /// Characters that look the same and are as wide as the cells are one piece of text.
    fn draw_row(
        &self,
        row: u16,
        y: Pixels,
        selected: Range<u16>,
        (ground, theme, window): (Hsla, &Theme, &Window),
        drawn: &mut Drawn,
    ) {
        let screen = self.parser.screen();
        let columns = screen.size().1.get();
        let x_of = |column: u16| self.origin.x + self.cell * f32::from(column);
        let mut piece: Option<(u16, String, Look)> = None;
        let mut under: Option<(u16, Hsla)> = None;
        let end_piece = |piece: &mut Option<(u16, String, Look)>, drawn: &mut Drawn| {
            let Some((start, text, look)) = piece.take() else {
                return;
            };
            if text.trim().is_empty() && !look.is_underlined {
                return;
            }
            let text = SharedString::from(text);
            let run = look.run(text.len());
            let line = window
                .text_system()
                .shape_line(text, SIZE, &[run], Some(self.cell));
            drawn.texts.push((point(x_of(start), y), line));
        };
        for column in 0..=columns {
            let cell = screen.cell(row, column).filter(|_| column < columns);
            let color_under = cell.and_then(|cell| {
                let chosen = selected.contains(&column).then_some(theme.selection);
                chosen.or_else(|| Look::of(cell, ground, theme).1)
            });
            if under.map(|it| it.1) != color_under {
                if let Some((start, color)) = under.take() {
                    let width = x_of(column) - x_of(start);
                    let at = point(x_of(start), y);
                    drawn
                        .grounds
                        .push((Bounds::new(at, size(width, ROW)), color));
                }
                under = color_under.map(|color| (column, color));
            }
            let Some(cell) = cell else {
                break;
            };
            if cell.is_wide_continuation() {
                continue;
            }
            let look = Look::of(cell, ground, theme).0;
            let text = if cell.has_contents() {
                cell.contents()
            } else {
                " "
            };
            if cell.is_wide() || text.chars().nth(1).is_some() {
                end_piece(&mut piece, drawn);
                let text = SharedString::from(text.to_owned());
                let run = look.run(text.len());
                let line = window.text_system().shape_line(text, SIZE, &[run], None);
                let room = self.cell * if cell.is_wide() { 2. } else { 1. };
                let aside = ((room - line.width()) / 2.).max(px(0.));
                drawn.texts.push((point(x_of(column) + aside, y), line));
                continue;
            }
            match &mut piece {
                Some((_, all, of_piece)) if *of_piece == look => all.push_str(text),
                _ => {
                    end_piece(&mut piece, drawn);
                    piece = Some((column, text.to_owned(), look));
                }
            }
        }
        end_piece(&mut piece, drawn);
    }
}

#[derive(Clone, Copy, PartialEq)]
struct Look {
    ink: Hsla,
    is_bold: bool,
    is_underlined: bool,
}

impl Look {
    /// Also the ground, if the cell has one of its own.
    fn of(cell: &vt100::Cell, ground: Hsla, theme: &Theme) -> (Self, Option<Hsla>) {
        let mut ink = color(cell.fgcolor(), theme);
        let mut under = color(cell.bgcolor(), theme);
        if cell.inverse() {
            (ink, under) = (
                Some(under.unwrap_or(ground)),
                Some(ink.unwrap_or(theme.body)),
            );
        }
        let ink = readable(ink.unwrap_or(theme.body), under.unwrap_or(ground));
        let look = Self {
            ink: if cell.dim() { ink.opacity(0.7) } else { ink },
            is_bold: cell.bold(),
            is_underlined: cell.underline(),
        };
        (look, under)
    }

    fn run(self, len: usize) -> TextRun {
        let weight = if self.is_bold {
            FontWeight::BOLD
        } else {
            FontWeight::NORMAL
        };
        let underline = self.is_underlined.then(|| UnderlineStyle {
            thickness: px(1.),
            color: Some(self.ink),
            wavy: false,
        });
        TextRun {
            underline,
            ..run_of(len, self.ink, weight)
        }
    }
}

fn run_of(len: usize, color: Hsla, weight: FontWeight) -> TextRun {
    TextRun {
        len,
        font: fonts::mono(weight),
        color,
        background_color: None,
        underline: None,
        strikethrough: None,
    }
}

/// One frame.
#[derive(Default)]
struct Drawn {
    grounds: Vec<(Bounds<Pixels>, Hsla)>,
    texts: Vec<(Point<Pixels>, ShapedLine)>,
    /// Whether it is filled, which it is while the keys go there.
    cursor: Option<(Bounds<Pixels>, bool)>,
    /// What the input method has not finished.
    over: Option<(Bounds<Pixels>, ShapedLine)>,
}

impl Drawn {
    fn paint(self, ground: Hsla, ink: Hsla, window: &mut Window, cx: &mut App) {
        for (bounds, color) in self.grounds {
            window.paint_quad(fill(bounds, color));
        }
        if let Some((bounds, true)) = self.cursor {
            // The character in it stays readable.
            window.paint_quad(fill(bounds, ink.opacity(0.35)));
        } else if let Some((bounds, false)) = self.cursor {
            window.paint_quad(outline(bounds, ink.opacity(0.5), gpui::BorderStyle::Solid));
        }
        for (at, line) in self.texts {
            // A character that cannot be drawn leaves its cell empty.
            let _ = line.paint(at, ROW, TextAlign::Left, None, window, cx);
        }
        if let Some((bounds, line)) = self.over {
            window.paint_quad(fill(bounds, ground));
            let _ = line.paint(bounds.origin, ROW, TextAlign::Left, None, window, cx);
        }
    }
}

impl EntityInputHandler for Terminal {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        _: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let text = &self.composed;
        text.get(from_utf16(text, range.start)..from_utf16(text, range.end))
            .map(str::to_owned)
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let end = self.composed.encode_utf16().count();
        Some(UTF16Selection {
            range: end..end,
            reversed: false,
        })
    }

    fn set_selected_text_range(&mut self, _: Range<usize>, _: &mut Window, _: &mut Context<Self>) {}

    fn text_length_utf16(&mut self, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        Some(self.composed.encode_utf16().count())
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        (!self.composed.is_empty()).then(|| 0..self.composed.encode_utf16().count())
    }

    /// The input method is done with it, so it counts as typed.
    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        let text = std::mem::take(&mut self.composed);
        if !text.is_empty() {
            self.send(text.into_bytes(), cx);
        }
    }

    fn replace_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.composed.clear();
        let text: String = text.chars().filter(|char| !char.is_control()).collect();
        if text.is_empty() {
            cx.notify();
        } else {
            self.send(text.into_bytes(), cx);
        }
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        _: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        text.clone_into(&mut self.composed);
        self.parser.screen_mut().set_scrollback(0);
        cx.notify();
    }

    /// Where the system puts the candidates.
    fn bounds_for_range(
        &mut self,
        range: Range<usize>,
        _: Bounds<Pixels>,
        window: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let (row, column) = self.parser.screen().cursor_position();
        let text = SharedString::from(self.composed.clone());
        let run = run_of(text.len(), Hsla::default(), FontWeight::NORMAL);
        let offset = from_utf16(&text, range.start);
        let line = window.text_system().shape_line(text, SIZE, &[run], None);
        let x = self.cell * f32::from(column) + line.x_for_index(offset);
        let at = self.origin + point(x, ROW * f32::from(row));
        Some(Bounds::new(at, size(self.cell, ROW)))
    }

    fn character_index_for_point(
        &mut self,
        _: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        None
    }
}

impl Focusable for Terminal {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

fn cell_of(window: &Window) -> Size<Pixels> {
    let text = window.text_system();
    let font = text.resolve_font(&fonts::mono(FontWeight::NORMAL));
    let width = text.em_advance(font, SIZE).unwrap_or(px(7.5));
    size(width, ROW)
}

impl Render for Terminal {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let ground = if theme.is_dark {
            theme.card_hover
        } else {
            theme.card
        };
        let ink = theme.ink;
        let (entity, painted, focus) = (cx.entity(), cx.entity(), self.focus.clone());
        let is_dragging = self.is_dragging;
        let back = self.parser.screen().scrollback();
        let screen = canvas(
            move |bounds, window, cx| {
                let cell = cell_of(window).width;
                entity.update(cx, |terminal, cx| {
                    terminal.measure(bounds, cell, cx);
                    terminal.draw(bounds, ground, window, &theme)
                })
            },
            move |bounds, drawn, window, cx| {
                let handler = ElementInputHandler::new(bounds, painted.clone());
                window.handle_input(&focus, handler, cx);
                window.with_content_mask(Some(gpui::ContentMask { bounds }), |window| {
                    drawn.paint(ground, ink, window, cx);
                });
                if is_dragging {
                    // It goes on outside of the terminal too.
                    let up = painted.clone();
                    window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                        if phase.capture() && event.dragging() {
                            painted.update(cx, |terminal, cx| terminal.drag_to(event, cx));
                        }
                    });
                    window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                        if phase.capture() {
                            up.update(cx, |terminal, cx| terminal.mouse_up(event, cx));
                        }
                    });
                }
            },
        );
        div()
            .id("terminal")
            .relative()
            .size_full()
            .key_context(CONTEXT)
            .track_focus(&self.focus)
            .cursor(CursorStyle::IBeam)
            .on_key_down(cx.listener(Self::key_down))
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(Self::select_all))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::mouse_down))
            .on_mouse_down(MouseButton::Right, cx.listener(Self::mouse_down))
            .on_mouse_down(MouseButton::Middle, cx.listener(Self::mouse_down))
            .on_scroll(cx.listener(Self::wheel))
            .child(screen.size_full())
            .children((back > 0).then(|| {
                let theme = cx.theme();
                div()
                    .id("more")
                    .absolute()
                    .bottom(px(6.))
                    .right(px(6.))
                    .px(px(10.))
                    .py(px(4.))
                    .rounded(px(7.))
                    .bg(theme.ink)
                    .cursor_pointer()
                    .child(super::words::mono(
                        say!("↓ {count} more", count = back),
                        11.,
                        theme.panel,
                    ))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(|terminal, _, _, cx| {
                        terminal.scroll_by(isize::MIN, cx);
                    }))
            }))
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use gpui::{Modifiers, MouseButton, TestAppContext, VisualTestContext, point, px};

    use super::{Terminal, TerminalEvent, bindings};
    use crate::settings::tests::with_file;
    use crate::ui::theme::Theme;

    type Told = Rc<RefCell<Vec<TerminalEvent>>>;

    fn open(cx: &mut TestAppContext) -> (gpui::Entity<Terminal>, Told, &mut VisualTestContext) {
        cx.update(|cx| {
            cx.set_global(Theme::light());
            cx.bind_keys(bindings());
        });
        let (terminal, cx) = cx.add_window_view(|_, cx| Terminal::new(cx));
        let told = Told::default();
        let hears = Rc::clone(&told);
        cx.update(|window, cx| {
            let subscription = cx.subscribe(&terminal, move |_, event, _| {
                hears.borrow_mut().push(event.clone());
            });
            subscription.detach();
            window.focus(&gpui::Focusable::focus_handle(&terminal, cx), cx);
        });
        cx.simulate_resize(gpui::size(px(600.), px(330.)));
        let room = terminal
            .update(cx, |terminal, _| terminal.room())
            .expect("a size");
        terminal.update(cx, |terminal, cx| terminal.set_size(room, cx));
        cx.run_until_parked();
        told.borrow_mut().clear();
        (terminal, told, cx)
    }

    fn typed(told: &Told) -> String {
        let events = std::mem::take(&mut *told.borrow_mut());
        let bytes = events.into_iter().flat_map(|event| match event {
            TerminalEvent::Typed(bytes) => bytes,
            other => panic!("{other:?}"),
        });
        String::from_utf8(bytes.collect()).expect("text")
    }

    #[gpui::test]
    fn every_key_but_one_goes_to_the_program(cx: &mut TestAppContext) {
        let (_, told, cx) = open(cx);
        cx.simulate_keystrokes("h i enter escape ctrl-c");
        assert_eq!(typed(&told), "hi\r\x1b\x03");
        cx.simulate_keystrokes("ctrl-g");
        assert_eq!(*told.borrow(), [TerminalEvent::Leaves]);
    }

    #[gpui::test]
    fn what_is_composed_is_sent_once_it_is_done(cx: &mut TestAppContext) {
        use gpui::EntityInputHandler as _;
        let (terminal, told, cx) = open(cx);
        cx.update(|window, cx| {
            terminal.update(cx, |terminal, cx| {
                terminal.replace_and_mark_text_in_range(None, "にほん", None, window, cx);
                assert_eq!(terminal.marked_text_range(window, cx), Some(0..3));
            });
        });
        // The input method has these keys.
        cx.simulate_keystrokes("enter");
        assert_eq!(typed(&told), "");
        cx.update(|window, cx| {
            terminal.update(cx, |terminal, cx| {
                terminal.replace_text_in_range(None, "日本", window, cx);
                assert_eq!(terminal.marked_text_range(window, cx), None);
            });
        });
        assert_eq!(typed(&told), "日本");
    }

    #[gpui::test]
    fn what_is_selected_is_copied_as_it_was_printed(cx: &mut TestAppContext) {
        let (terminal, _, cx) = open(cx);
        // So many rows that the first ones are only in the scrollback.
        let rows: Vec<String> = (0..60).map(|row| format!("row {row}\r\n")).collect();
        let text = format!("{}日本 and more", rows.concat());
        terminal.update(cx, |terminal, cx| terminal.print(text.as_bytes(), cx));
        cx.run_until_parked();
        cx.simulate_keystrokes("cmd-a cmd-c");
        let copied = cx
            .read_from_clipboard()
            .and_then(|item| item.text())
            .expect("a text");
        assert!(copied.starts_with("row 0\nrow 1\n"), "{copied}");
        assert!(
            copied.trim_end().ends_with("row 59\n日本 and more"),
            "{copied}"
        );
        let (at, cell) = terminal.update(cx, |terminal, _| {
            let row = terminal.parser.screen().cursor_position().0;
            (
                terminal.origin + point(px(0.), super::ROW * (f32::from(row) + 0.5)),
                terminal.cell,
            )
        });
        let none = Modifiers::none();
        cx.simulate_mouse_down(at, MouseButton::Left, none);
        cx.simulate_mouse_move(at + point(cell * 8., px(0.)), MouseButton::Left, none);
        cx.simulate_mouse_up(at + point(cell * 8., px(0.)), MouseButton::Left, none);
        cx.simulate_keystrokes("cmd-c");
        let copied = cx.read_from_clipboard().and_then(|item| item.text());
        assert_eq!(copied.as_deref(), Some("日本 and"));
    }

    #[gpui::test]
    fn an_agent_writes_the_clipboard_only_if_the_person_lets_it(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        cx.update(crate::set_up);
        let (terminal, _, cx) = open(cx);
        // It takes the mouse.
        terminal.update(cx, |terminal, cx| {
            terminal.print(b"\x1b[?1000h\x1b[?1006h", cx);
        });
        let copies = |cx: &mut VisualTestContext| {
            cx.write_to_clipboard(gpui::ClipboardItem::new_string("mine".to_owned()));
            let at = terminal.read_with(cx, |terminal, _| terminal.origin);
            cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::none());
            cx.simulate_mouse_up(at, MouseButton::Left, Modifiers::none());
            // `hi`, as a program in the terminal writes it.
            terminal.update(cx, |terminal, cx| {
                terminal.print(b"\x1b]52;c;aGk=\x07", cx);
            });
            cx.read_from_clipboard().and_then(|item| item.text())
        };
        assert_eq!(copies(cx).as_deref(), Some("hi"));
        let _home = with_file("[clipboard]\ncopy = false\n", cx);
        assert_eq!(copies(cx).as_deref(), Some("mine"));
    }
}
