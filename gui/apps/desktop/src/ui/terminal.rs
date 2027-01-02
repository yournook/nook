//! The terminal of a program that runs somewhere else. It draws what the program printed, and hands
//! over the keys, what the input method wrote, a paste, and the mouse.

use std::collections::BTreeMap;
use std::num::NonZeroU16;
use std::ops::Range;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    App, Bounds, ClipboardItem, Context, CursorStyle, ElementInputHandler, EntityInputHandler,
    EventEmitter, FocusHandle, Focusable, FontWeight, Hsla, KeyBinding, KeyDownEvent, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, Render, Rgba, ScrollEvent,
    ShapedLine, SharedString, Size, TextAlign, TextRun, UTF16Selection, UnderlineStyle, Window,
    canvas, div, fill, outline, point, prelude::*, px, rgb, size,
};
use nook_app_model::nook_client::ui_settings::Setting;
use nook_app_model::nook_protocol::terminal::TerminalSize;
use nook_app_model::talk::{Direct, Picture, Talk};
use nook_app_model::terminal::keys::{self, Button, Mouse};
use nook_app_model::terminal::{Colors, Cursor, Place, Rgb, Row, Viewed, columns_of};
use nook_words::say;

use super::buffer::from_utf16;
use super::field::{Copy, Paste, SelectAll};
use super::fonts;
use super::theme::{ActiveTheme as _, Theme};
use crate::settings::is_on;

pub const CONTEXT: &str = "Terminal";
const SIZE: Pixels = px(12.5);
/// As high as a character of the font, so that the lines of a box meet.
const ROW: Pixels = px(16.5);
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TerminalEvent {
    /// `ctrl+g`, the only key that is not for the program.
    Leaves,
    /// The program did not get what the person typed.
    NoWay,
}

/// The program, as the terminal needs it.
pub trait Program: 'static {
    fn set_room(&self, room: TerminalSize);
    /// As [`Talk::picture`].
    fn picture(
        &self,
        viewed: &mut Viewed,
        from: Option<usize>,
        count: usize,
        colors: &Colors,
    ) -> Option<Picture>;
    /// As [`Talk::type_in`].
    fn type_in(&self, typed: Direct<'_>) -> Option<bool>;
    fn take_copied(&self) -> Option<String>;
    fn word_at(&self, at: Place) -> (Place, Place);
    fn text(&self, from: Place, to: Place) -> String;
}

impl Program for Arc<Talk> {
    fn set_room(&self, room: TerminalSize) {
        Talk::set_room(self, room);
    }

    fn picture(
        &self,
        viewed: &mut Viewed,
        from: Option<usize>,
        count: usize,
        colors: &Colors,
    ) -> Option<Picture> {
        Talk::picture(self, viewed, from, count, colors)
    }

    fn type_in(&self, typed: Direct<'_>) -> Option<bool> {
        Talk::type_in(self, typed)
    }

    fn take_copied(&self) -> Option<String> {
        Talk::take_copied(self)
    }

    fn word_at(&self, at: Place) -> (Place, Place) {
        Talk::word_at(self, at)
    }

    fn text(&self, from: Place, to: Place) -> String {
        Talk::text(self, from, to)
    }
}

/// What was there when it was drawn last.
#[derive(Default)]
struct Shown {
    viewed: Viewed,
    rows: BTreeMap<usize, Row>,
    /// All rows that can be scrolled to.
    all: Range<usize>,
    /// The first one that is visible.
    first: usize,
    /// The first one of the screen of the program.
    top: usize,
    /// Those of the program.
    columns: u16,
    cursor: Option<Cursor>,
    takes_mouse: bool,
}

impl Shown {
    fn take(&mut self, picture: Picture, count: usize) {
        let first = picture.first;
        let visible = first..(first + count).min(picture.rows.end);
        self.rows.retain(|row, _| visible.contains(row));
        self.rows.extend(picture.news);
        self.all = picture.rows;
        self.first = first;
        self.top = self.all.end - usize::from(picture.size.rows.get());
        self.columns = picture.size.cols.get();
        self.cursor = picture.cursor;
        self.takes_mouse = picture.takes_wheel;
    }

    /// The first row that is visible while it is not scrolled back.
    fn last(&self, count: usize) -> usize {
        self.all.end.saturating_sub(count).max(self.all.start)
    }
}

#[derive(Clone, Copy, Debug)]
struct Selection {
    anchor: Place,
    head: Place,
}

impl Selection {
    fn ends(&self) -> (Place, Place) {
        (self.anchor.min(self.head), self.anchor.max(self.head))
    }
}

pub struct Terminal {
    program: Box<dyn Program>,
    shown: Shown,
    /// The first visible row while the person looks at what was before.
    from: Option<usize>,
    focus: FocusHandle,
    /// How much room there is, which is not always what the program has.
    room: TerminalSize,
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

impl Terminal {
    #[must_use]
    pub fn new(program: impl Program, cx: &mut Context<Self>) -> Self {
        Self {
            program: Box::new(program),
            shown: Shown::default(),
            from: None,
            focus: cx.focus_handle(),
            room: TerminalSize::DEFAULT,
            composed: String::new(),
            selection: None,
            is_dragging: false,
            released_at: None,
            rest: 0.,
            origin: Point::default(),
            cell: px(7.5),
        }
    }

    /// The program has printed something.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        let is_his = { self.released_at }.is_some_and(|at| at.elapsed() < COPIES_WITHIN);
        let copied = self.program.take_copied();
        if let Some(text) = copied.filter(|_| is_his && is_on(Setting::Copy, cx)) {
            self.released_at = None;
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
        cx.notify();
    }

    fn count(&self) -> usize {
        usize::from(self.room.rows.get())
    }

    /// Back in what was printed, or forth.
    pub fn scroll_by(&mut self, rows: isize, cx: &mut Context<Self>) {
        let first = self
            .shown
            .first
            .saturating_add_signed(rows.saturating_neg());
        let first = first.max(self.shown.all.start);
        self.from = Some(first).filter(|first| *first < self.shown.last(self.count()));
        cx.notify();
    }

    /// Returns whether the program has a use for it.
    fn send(&mut self, typed: Direct<'_>, cx: &mut Context<Self>) -> bool {
        let Some(is_sent) = self.program.type_in(typed) else {
            return false;
        };
        if !is_sent {
            cx.emit(TerminalEvent::NoWay);
        }
        (self.from, self.selection) = (None, None);
        cx.notify();
        true
    }

    fn key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        if !self.composed.is_empty() {
            return;
        }
        if keystroke.key == "g" && keystroke.modifiers == gpui::Modifiers::control() {
            cx.emit(TerminalEvent::Leaves);
        } else if !self.send(
            Direct::Key(&keystroke.key, modifiers_of(keystroke.modifiers)),
            cx,
        ) {
            return;
        }
        cx.stop_propagation();
    }

    fn paste(&mut self, _: &Paste, _: &mut Window, cx: &mut Context<Self>) {
        let text = cx.read_from_clipboard().and_then(|item| item.text());
        if let Some(text) = text.filter(|text| !text.is_empty()) {
            self.send(Direct::Paste(&text), cx);
        }
    }

    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a float is saturated when it becomes an integer"
    )]
    fn place_at(&self, at: Point<Pixels>, part: f32) -> Place {
        let at = at - self.origin;
        let column = (at.x / self.cell + part).max(0.) as u16;
        let row = (at.y / ROW).max(0.) as usize;
        Place {
            row: self.shown.first + row.min(self.count() - 1),
            column: column.min(self.shown.columns),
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
        // With shift, the person selects as if the program did not want it.
        if modifiers.shift || !self.shown.takes_mouse {
            return false;
        }
        let Place { row, column } = self.place_at(at, 0.);
        // Of what was before, the program knows nothing.
        if let Some(row) = { row.checked_sub(self.shown.top) }.and_then(|it| u16::try_from(it).ok())
        {
            let event = Direct::Mouse(event, modifiers_of(modifiers), (column, row));
            if self.program.type_in(event) == Some(false) {
                cx.emit(TerminalEvent::NoWay);
            }
        }
        true
    }

    fn mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        cx.notify();
        let Some(button) = button_of(event.button) else {
            return;
        };
        let down = Mouse::Down(button);
        if self.tell_mouse(down, event.modifiers, event.position, cx) {
            self.is_dragging = button == Button::Left;
            self.selection = None;
            return;
        }
        if button != Button::Left {
            return;
        }
        let place = self.place_at(event.position, 0.5);
        let selected = match event.click_count {
            1 => {
                self.is_dragging = true;
                let anchor = self.selection.filter(|_| event.modifiers.shift);
                (anchor.map_or(place, |it| it.anchor), place)
            }
            2 => self.program.word_at(self.place_at(event.position, 0.)),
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
        let drag = Mouse::Drag(Button::Left);
        if self.tell_mouse(drag, event.modifiers, event.position, cx) {
            return;
        }
        let rows = f32::from(self.room.rows.get());
        if event.position.y < self.origin.y {
            self.scroll_by(1, cx);
        } else if event.position.y > self.origin.y + ROW * rows {
            self.scroll_by(-1, cx);
        }
        let head = self.place_at(event.position, 0.5);
        if let Some(selection) = &mut self.selection {
            selection.head = head;
        }
        cx.notify();
    }

    fn mouse_up(&mut self, event: &MouseUpEvent, cx: &mut Context<Self>) {
        self.is_dragging = false;
        let up = button_of(event.button).map(Mouse::Up);
        if up.is_some_and(|up| self.tell_mouse(up, event.modifiers, event.position, cx)) {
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

    fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        let Some((from, to)) = self.selection.as_ref().map(Selection::ends) else {
            return;
        };
        let text = self.program.text(from, to);
        if !text.trim().is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    fn select_all(&mut self, _: &SelectAll, _: &mut Window, cx: &mut Context<Self>) {
        let Range { start, end } = self.shown.all;
        self.selection = Some(Selection {
            anchor: Place {
                row: start,
                column: 0,
            },
            head: Place {
                row: end.saturating_sub(1),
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
    fn measure(&mut self, bounds: Bounds<Pixels>, cell: Pixels) {
        (self.origin, self.cell) = (bounds.origin, cell);
        let count = |room: Pixels, each: Pixels| NonZeroU16::new((room / each) as u16);
        let (rows, cols) = (
            count(bounds.size.height, ROW),
            count(bounds.size.width, cell),
        );
        let room = rows
            .zip(cols)
            .map(|(rows, cols)| TerminalSize { rows, cols });
        if let Some(room) = room {
            self.room = room;
            self.program.set_room(room);
        }
    }

    /// Until the program has printed again what was before, the last picture stays.
    fn look(&mut self, colors: &Colors) {
        let count = self.count();
        let viewed = &mut self.shown.viewed;
        if let Some(picture) = self.program.picture(viewed, self.from, count, colors) {
            self.shown.take(picture, count);
        }
    }

    fn draw(&self, bounds: Bounds<Pixels>, window: &Window, theme: &Theme) -> Drawn {
        let mut drawn = Drawn::default();
        let selected = self.selection.as_ref().map(Selection::ends);
        let place = |at: Place| {
            let row = at.row.checked_sub(self.shown.first)?;
            let row = u16::try_from(row).ok()?;
            let offset = point(self.cell * f32::from(at.column), ROW * f32::from(row));
            (row < self.room.rows.get()).then(|| bounds.origin + offset)
        };
        for (row, runs) in &self.shown.rows {
            let (row, column) = (*row, 0);
            let Some(start) = place(Place { row, column }) else {
                continue;
            };
            let chosen = selected.map_or(0..0, |(from, to)| columns_of(from, to, row));
            self.draw_row(start, runs, chosen, (theme, window), &mut drawn);
        }
        let Some((cursor, at)) = { self.shown.cursor }.and_then(|it| Some((it, place(it.at)?)))
        else {
            return drawn;
        };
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
        } else if self.from.is_none() {
            let width = self.cell * f32::from(cursor.columns);
            let is_focused = self.focus.is_focused(window);
            drawn.cursor = Some((Bounds::new(at, size(width, ROW)), is_focused));
        }
        drawn
    }

    fn draw_row(
        &self,
        start: Point<Pixels>,
        row: &Row,
        chosen: Range<u16>,
        (theme, window): (&Theme, &Window),
        drawn: &mut Drawn,
    ) {
        let mut ground = |columns: Range<u16>, color: Hsla| {
            let at = start + point(self.cell * f32::from(columns.start), px(0.));
            let width = self.cell * f32::from(columns.end - columns.start);
            drawn
                .grounds
                .push((Bounds::new(at, size(width, ROW)), color));
        };
        for run in row {
            if let Some(under) = run.look.under {
                ground(run.column..run.column + run.columns, color(under));
            }
        }
        if !chosen.is_empty() {
            let end = chosen.end.min(self.shown.columns).max(chosen.start);
            ground(chosen.start..end, theme.selection);
        }
        for run in row {
            let at = start + point(self.cell * f32::from(run.column), px(0.));
            let text = SharedString::from(run.text.clone());
            let ink = color(run.look.ink);
            let ink = if run.look.is_dim {
                ink.opacity(0.7)
            } else {
                ink
            };
            let weight = if run.look.is_bold {
                FontWeight::BOLD
            } else {
                FontWeight::NORMAL
            };
            let underline = run.look.is_underlined.then_some(UnderlineStyle {
                thickness: px(1.),
                color: Some(ink),
                wavy: false,
            });
            let look = TextRun {
                underline,
                ..run_of(text.len(), ink, weight)
            };
            let is_alone = usize::from(run.columns) != text.chars().count();
            let width = (!is_alone).then_some(self.cell);
            let line = { window.text_system() }.shape_line(text, SIZE, &[look], width);
            let aside = if is_alone {
                let room = self.cell * f32::from(run.columns);
                ((room - line.width()) / 2.).max(px(0.))
            } else {
                px(0.)
            };
            drawn.texts.push((at + point(aside, px(0.)), line));
        }
    }
}

fn color(Rgb(color): Rgb) -> Hsla {
    rgb(color).into()
}

#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "a float is saturated when it becomes an integer"
)]
fn colors_of(theme: &Theme) -> Colors {
    let plain = |color: Hsla| {
        let Rgba { r, g, b, .. } = color.to_rgb();
        let [red, green, blue] = [r, g, b].map(|part| (part * 255.).round() as u8);
        Rgb(u32::from_be_bytes([0, red, green, blue]))
    };
    Colors {
        ground: plain(ground_of(theme)),
        body: plain(theme.body),
        dim: plain(theme.dim),
        red: plain(theme.red),
        green: plain(theme.green),
        yellow: plain(theme.yellow),
        blue: plain(theme.blue),
        mauve: plain(theme.mauve),
        cyan: plain(theme.cyan),
    }
}

fn ground_of(theme: &Theme) -> Hsla {
    if theme.is_dark {
        theme.card_hover
    } else {
        theme.card
    }
}

fn modifiers_of(modifiers: gpui::Modifiers) -> keys::Modifiers {
    keys::Modifiers {
        control: modifiers.control,
        alt: modifiers.alt,
        shift: modifiers.shift,
        platform: modifiers.platform,
    }
}

fn button_of(button: MouseButton) -> Option<Button> {
    Some(match button {
        MouseButton::Left => Button::Left,
        MouseButton::Middle => Button::Middle,
        MouseButton::Right => Button::Right,
        MouseButton::Navigate(_) => return None,
    })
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
            self.send(Direct::Text(&text), cx);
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
            self.send(Direct::Text(&text), cx);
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
        self.from = None;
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
        let Place { row, column } = self.shown.cursor?.at;
        let text = SharedString::from(self.composed.clone());
        let run = run_of(text.len(), Hsla::default(), FontWeight::NORMAL);
        let offset = from_utf16(&text, range.start);
        let line = window.text_system().shape_line(text, SIZE, &[run], None);
        let x = self.cell * f32::from(column) + line.x_for_index(offset);
        let row = u16::try_from(row.checked_sub(self.shown.first)?).ok()?;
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
        let (ground, colors) = (ground_of(&theme), colors_of(&theme));
        let ink = theme.ink;
        let (entity, painted, focus) = (cx.entity(), cx.entity(), self.focus.clone());
        let is_dragging = self.is_dragging;
        let last = self.shown.last(self.count());
        let back = self.from.map(|from| last.saturating_sub(from));
        let screen = canvas(
            move |bounds, window, cx| {
                let cell = cell_of(window).width;
                entity.update(cx, |terminal, _| {
                    terminal.measure(bounds, cell);
                    terminal.look(&colors);
                    terminal.draw(bounds, window, &theme)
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
            .children(back.map(|back| {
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
mod tests;
