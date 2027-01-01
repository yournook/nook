//! Any number of lines of code or of a log, of which only the visible ones are built. What is
//! selected goes over lines that are not visible, and is copied without numbers and signs.

use std::cell::RefCell;
use std::fmt::Write as _;
use std::ops::Range;
use std::rc::Rc;

use gpui::{
    AnyElement, App, Bounds, ClipboardItem, Context, CursorStyle, Element, ElementId, EventEmitter,
    FocusHandle, Focusable, FontWeight, GlobalElementId, Hsla, InspectorElementId, KeyBinding,
    LayoutId, ListAlignment, ListOffset, ListState, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, Pixels, Point, SharedString, Style, TextRun, Window, canvas, div, fill, list,
    prelude::*, px, relative, size,
};

use super::block::Block;
use super::buffer::word_at;
use super::field::{Copy, SelectAll};
use super::fonts;
use super::scrollbar::{Tick, scrollbar};
use super::theme::{ActiveTheme as _, Theme};

const CONTEXT: &str = "Lines";
pub const ROW: Pixels = px(20.);
const SIZE: Pixels = px(12.5);
/// Built above and below what is visible, so that fast scrolling shows no gaps.
const OVERDRAW: Pixels = px(200.);

#[must_use]
pub fn bindings() -> Vec<KeyBinding> {
    vec![
        KeyBinding::new("cmd-c", Copy, Some(CONTEXT)),
        KeyBinding::new("cmd-a", SelectAll, Some(CONTEXT)),
    ]
}

/// What a line has more than one of if two versions are beside each other.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Left,
    Right,
}

#[derive(Clone, Debug, Default)]
pub struct Line {
    /// One for the whole width, or one for each side.
    pub cells: Vec<Cell>,
    /// It is what a reason is about.
    pub is_marked: bool,
    /// A person can write a note on it.
    pub takes_note: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Cell {
    /// The columns of numbers in front, of which some are empty.
    pub numbers: Vec<Option<u32>>,
    pub sign: Option<char>,
    pub text: SharedString,
    /// Parts of the text with a background of their own, in their order.
    pub words: Vec<(Range<usize>, Hsla)>,
    pub color: Hsla,
    pub background: Option<Hsla>,
    pub is_strong: bool,
    /// Sentences, and not code.
    pub is_prose: bool,
}

pub trait Source: 'static {
    fn count(&self) -> usize;

    /// Called in each frame for each visible line, so it must be quick.
    fn line(&self, at: usize, theme: &Theme) -> Line;

    /// What is copied. `None` if there is nothing on this side.
    fn text(&self, at: usize, side: Side) -> Option<SharedString>;

    /// What stands under a line, such as the note on it.
    fn below(&self, _at: usize) -> Option<AnyElement> {
        None
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Place {
    line: usize,
    offset: usize,
}

#[derive(Clone, Copy, Debug)]
struct Selection {
    side: Side,
    anchor: Place,
    head: Place,
}

impl Selection {
    fn ends(&self) -> (Place, Place) {
        (self.anchor.min(self.head), self.anchor.max(self.head))
    }

    /// The part of a line that is selected. The end is open if the next line is selected too.
    fn of(&self, line: usize, side: Side) -> Option<Range<usize>> {
        let (start, end) = self.ends();
        if side != self.side || start == end || !(start.line..=end.line).contains(&line) {
            return None;
        }
        let from = if line == start.line { start.offset } else { 0 };
        let to = if line == end.line {
            end.offset
        } else {
            usize::MAX
        };
        Some(from..to)
    }
}

struct Painted {
    line: usize,
    side: Side,
    bounds: Bounds<Pixels>,
    block: Rc<Block>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LinesEvent {
    /// The person wants to write a note on this line.
    Note(usize),
    /// The line of [`Lines::await_line`] is on the screen.
    Shown,
}

pub struct Lines {
    source: Rc<dyn Source>,
    list: ListState,
    focus: FocusHandle,
    selection: Option<Selection>,
    /// The place of the mouse while the person selects.
    drag: Option<Point<Pixels>>,
    painted: Rc<RefCell<Vec<Painted>>>,
    ticks: Rc<[Tick]>,
    awaited: Option<Awaited>,
}

#[derive(Clone, Copy)]
struct Awaited {
    line: usize,
    /// The lines before it can be higher than the window.
    has_moved: bool,
}

/// So much of a line can be read.
const READABLE: Pixels = px(16.);

impl EventEmitter<LinesEvent> for Lines {}

impl Lines {
    #[must_use]
    pub fn new(source: Rc<dyn Source>, cx: &mut Context<Self>) -> Self {
        let list = ListState::new(source.count(), ListAlignment::Top, OVERDRAW);
        Self {
            list: list.with_uniform_item_height(ROW),
            source,
            focus: cx.focus_handle(),
            selection: None,
            drag: None,
            painted: Rc::default(),
            ticks: Rc::new([]),
            awaited: None,
        }
    }

    /// Shows something else, from its start.
    pub fn show(&mut self, source: Rc<dyn Source>, cx: &mut Context<Self>) {
        self.list.reset_with_uniform_height(source.count(), ROW);
        self.source = source;
        self.selection = None;
        self.drag = None;
        cx.notify();
    }

    /// Shows the same lines with a change that can make some of them higher or lower.
    pub fn update(
        &mut self,
        source: Rc<dyn Source>,
        changed: Range<usize>,
        cx: &mut Context<Self>,
    ) {
        let count = self.list.item_count();
        let new = source.count();
        if new > count {
            self.list.splice(count..count, new - count);
        } else if new < count {
            self.list.splice(new..count, 0);
            self.selection = None;
        }
        self.list
            .remeasure_items(changed.start.min(new)..changed.end.min(new));
        self.source = source;
        cx.notify();
    }

    /// The marks beside the scrollbar.
    pub fn set_ticks(&mut self, ticks: impl Into<Rc<[Tick]>>, cx: &mut Context<Self>) {
        self.ticks = ticks.into();
        cx.notify();
    }

    /// With some of the lines before it.
    pub fn scroll_to(&mut self, line: usize, cx: &mut Context<Self>) {
        self.list.scroll_to(ListOffset {
            item_ix: line.saturating_sub(3),
            offset_in_item: px(0.),
        });
        cx.notify();
    }

    /// Tells once when this line was on the screen, and brings it there at first. Any earlier one is
    /// not waited for anymore.
    pub fn await_line(&mut self, line: Option<usize>, cx: &mut Context<Self>) {
        self.awaited = line.map(|line| Awaited {
            line,
            has_moved: false,
        });
        cx.notify();
    }

    fn is_shown(&self, line: usize) -> bool {
        if self.list.item_count() == 0 {
            return true;
        }
        let window = self.list.viewport_bounds();
        self.list.bounds_for_item(line).is_some_and(|line| {
            let shown = line.intersect(&window).size.height;
            shown > px(0.) && shown >= READABLE.min(line.size.height)
        })
    }

    /// After a frame.
    fn look_for_awaited(&mut self, cx: &mut Context<Self>) {
        let Some(awaited) = &mut self.awaited else {
            return;
        };
        let line = awaited.line;
        if !awaited.has_moved {
            awaited.has_moved = true;
            if !self.is_shown(line) {
                self.list.scroll_to(ListOffset {
                    item_ix: line,
                    offset_in_item: px(0.),
                });
                return cx.notify();
            }
        }
        if self.is_shown(line) {
            self.awaited = None;
            cx.emit(LinesEvent::Shown);
        }
    }

    pub fn scroll_by(&mut self, distance: Pixels, cx: &mut Context<Self>) {
        self.list.scroll_by(distance);
        cx.notify();
    }

    #[must_use]
    pub fn height(&self) -> Pixels {
        self.list.viewport_bounds().size.height
    }

    #[must_use]
    pub fn first_visible(&self) -> usize {
        self.list.logical_scroll_top().item_ix
    }

    #[must_use]
    pub fn is_at_end(&self) -> bool {
        self.list.is_scrolled_to_end().unwrap_or(true)
    }

    pub fn scroll_to_end(&mut self, cx: &mut Context<Self>) {
        self.list.scroll_to_end();
        cx.notify();
    }

    #[must_use]
    pub fn selected(&self) -> Option<String> {
        let selection = self.selection?;
        let (start, end) = selection.ends();
        let mut text = String::new();
        let mut is_first = true;
        for line in start.line..=end.line {
            let (Some(part), Some(shown)) = (
                selection.of(line, selection.side),
                self.source.text(line, selection.side),
            ) else {
                continue;
            };
            let to = part.end.min(shown.len());
            let part = shown.get(part.start.min(to)..to).unwrap_or_default();
            let between = if is_first { "" } else { "\n" };
            is_first = false;
            // Writing to a `String` cannot fail.
            let _ = write!(text, "{between}{part}");
        }
        Some(text).filter(|text| !text.is_empty())
    }

    fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = self.selected() {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    fn select_all(&mut self, _: &SelectAll, _: &mut Window, cx: &mut Context<Self>) {
        let Some(last) = self.source.count().checked_sub(1) else {
            return;
        };
        let side = self.selection.map_or(Side::Right, |it| it.side);
        let offset = self.source.text(last, side).map_or(0, |text| text.len());
        self.selection = Some(Selection {
            side,
            anchor: Place { line: 0, offset: 0 },
            head: Place { line: last, offset },
        });
        cx.notify();
    }

    /// The place in the text nearest to a point of the window, on `side` if it is given.
    fn place_at(&self, at: Point<Pixels>, side: Option<Side>) -> Option<(Side, Place)> {
        let painted = self.painted.borrow();
        let side = side.or_else(|| {
            let hit = painted.iter().find(|it| it.bounds.contains(&at));
            let hit = hit.or_else(|| {
                // In front of the text, where the numbers are.
                let row = |it: &&Painted| (it.bounds.top()..it.bounds.bottom()).contains(&at.y);
                painted
                    .iter()
                    .find(|it| row(it) && it.bounds.right() > at.x)
            });
            hit.or(painted.last()).map(|it| it.side)
        })?;
        let mut of_side = painted.iter().filter(|it| it.side == side);
        let first = of_side.clone().min_by_key(|it| it.line)?;
        let hit = of_side
            .clone()
            .find(|it| (it.bounds.top()..it.bounds.bottom()).contains(&at.y));
        let line = if at.y < first.bounds.top() {
            first
        } else {
            // Between two lines is what stands under the upper one.
            let above = of_side.by_ref().filter(|it| it.bounds.top() <= at.y);
            hit.or_else(|| above.max_by_key(|it| it.line))?
        };
        let offset = line.block.offset_at(at - line.bounds.origin);
        Some((
            side,
            Place {
                line: line.line,
                offset,
            },
        ))
    }

    fn mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        let extended = self.selection.filter(|_| event.modifiers.shift);
        let Some((side, place)) = self.place_at(event.position, extended.map(|it| it.side)) else {
            return;
        };
        let whole = |from: usize, to: usize| {
            let at = |offset| Place {
                line: place.line,
                offset,
            };
            Selection {
                side,
                anchor: at(from),
                head: at(to),
            }
        };
        let text = self.source.text(place.line, side).unwrap_or_default();
        self.selection = Some(match event.click_count {
            2 => {
                let word = word_at(&text, place.offset);
                whole(word.start, word.end)
            }
            3.. => whole(0, text.len()),
            _ => {
                self.drag = Some(event.position);
                let anchor = extended.map_or(place, |it| it.anchor);
                Selection {
                    side,
                    anchor,
                    head: place,
                }
            }
        });
        cx.notify();
    }

    fn drag_to(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        self.drag = Some(at);
        if let Some(selection) = self.selection
            && let Some((_, head)) = self.place_at(at, Some(selection.side))
        {
            self.selection = Some(Selection { head, ..selection });
        }
        cx.notify();
    }

    fn mouse_up(&mut self, _: &MouseUpEvent, _: &mut Window, _: &mut Context<Self>) {
        self.drag = None;
    }

    /// Goes on while the mouse is above or below what is visible, the faster the farther away.
    fn scroll_while_dragging(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(at) = self.drag else {
            return;
        };
        let bounds = self.list.viewport_bounds();
        let beyond = (at.y - bounds.bottom()).max(px(0.)) + (at.y - bounds.top()).min(px(0.));
        if beyond != px(0.) {
            self.list.scroll_by(beyond / 4.);
            cx.on_next_frame(window, move |lines, _, cx| {
                if lines.drag.is_some() {
                    lines.drag_to(at, cx);
                }
            });
        }
    }

    fn row(&self, at: usize, on_note: impl Fn(usize, &mut App) + 'static, cx: &App) -> AnyElement {
        let theme = cx.theme();
        let Some(line) = (at < self.source.count()).then(|| self.source.line(at, theme)) else {
            return div().into_any_element();
        };
        let is_pair = line.cells.len() > 1;
        let cells = line.cells.into_iter().enumerate().map(|(column, cell)| {
            let side = if is_pair && column == 0 {
                Side::Left
            } else {
                Side::Right
            };
            self.cell(at, side, cell, line.is_marked, theme)
        });
        let row = div().relative().flex().w_full().min_h(ROW).children(cells);
        let row = row.when(line.is_marked, |row| {
            let bar = div().absolute().left_0().top_0().bottom_0().w(px(3.));
            row.bg(theme.marked).child(bar.bg(theme.yellow_line))
        });
        let row = row.when(line.takes_note, |row| {
            row.group("line").child(
                div()
                    .id(("note", at))
                    .absolute()
                    .left(px(6.))
                    .top(px(1.))
                    .size(px(18.))
                    .rounded(px(6.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(theme.ink)
                    .text_color(theme.panel)
                    .font(fonts::sans(FontWeight::BOLD))
                    .text_size(px(13.))
                    .cursor_pointer()
                    .invisible()
                    .group_hover("line", Styled::visible)
                    .child("+")
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(move |_, _, cx| on_note(at, cx)),
            )
        });
        div()
            .w_full()
            .child(row)
            .children(self.source.below(at))
            .into_any_element()
    }

    fn cell(&self, at: usize, side: Side, cell: Cell, is_marked: bool, theme: &Theme) -> gpui::Div {
        let numbers = cell.numbers.iter().map(|number| {
            div()
                .flex_none()
                .w(px(44.))
                .pr(px(10.))
                .text_right()
                .text_color(theme.dim.opacity(0.7))
                .children(number.map(|number| number.to_string()))
        });
        let weight = if cell.is_strong {
            FontWeight::BOLD
        } else {
            FontWeight::NORMAL
        };
        div()
            .flex()
            .flex_1()
            .min_w_0()
            .pl(px(if cell.numbers.is_empty() { 18. } else { 0. }))
            .font(font_of(&cell, weight))
            .text_size(SIZE)
            .line_height(ROW)
            .text_color(cell.color)
            .when_some(cell.background.filter(|_| !is_marked), |it, color| {
                it.bg(color)
            })
            .children(numbers)
            .children(cell.sign.map(|sign| {
                div()
                    .flex_none()
                    .w(px(22.))
                    .pl(px(8.))
                    .child(SharedString::from(sign.to_string()))
            }))
            .child(div().flex_1().min_w_0().pr(px(14.)).child(CellText {
                line: at,
                side,
                selected: self.selection.and_then(|it| it.of(at, side)),
                painted: Rc::clone(&self.painted),
                runs: runs(&cell, weight),
                text: cell.text,
            }))
    }
}

fn font_of(cell: &Cell, weight: FontWeight) -> gpui::Font {
    if cell.is_prose {
        fonts::sans(weight)
    } else {
        fonts::mono(weight)
    }
}

fn runs(cell: &Cell, weight: FontWeight) -> Vec<TextRun> {
    let run = |len, background_color| TextRun {
        len,
        font: font_of(cell, weight),
        color: cell.color,
        background_color,
        underline: None,
        strikethrough: None,
    };
    let mut runs = Vec::with_capacity(cell.words.len() * 2 + 1);
    let mut end = 0;
    for (word, color) in &cell.words {
        runs.push(run(word.start - end, None));
        runs.push(run(word.len(), Some(*color)));
        end = word.end;
    }
    runs.push(run(cell.text.len() - end, None));
    runs
}

impl Focusable for Lines {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Lines {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.scroll_while_dragging(window, cx);
        self.painted.borrow_mut().clear();
        let entity = cx.entity();
        let (is_dragging, is_awaited) = (self.drag.is_some(), self.awaited.is_some());
        let rows = list(self.list.clone(), move |at, _, cx| {
            let to_note = entity.downgrade();
            let on_note = move |at, cx: &mut App| {
                // The view can be gone by then.
                let _ = to_note.update(cx, |_, cx| cx.emit(LinesEvent::Note(at)));
            };
            entity.read(cx).row(at, on_note, cx)
        });
        let entity = cx.entity();
        let outside = canvas(
            |_, _, _| {},
            move |_, (), window, cx| {
                if is_awaited {
                    let lines = entity.clone();
                    cx.defer(move |cx| lines.update(cx, Self::look_for_awaited));
                }
                if is_dragging {
                    window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                        if phase.capture() && event.dragging() {
                            entity.update(cx, |lines, cx| lines.drag_to(event.position, cx));
                        }
                    });
                }
            },
        );
        div()
            .relative()
            .size_full()
            .key_context(CONTEXT)
            .track_focus(&self.focus)
            .cursor(CursorStyle::IBeam)
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::select_all))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::mouse_down))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::mouse_up))
            .child(rows.size_full().py(px(6.)))
            .child(outside.absolute().size_0())
            .child(scrollbar(
                "lines-scrollbar",
                &self.list,
                Rc::clone(&self.ticks),
            ))
    }
}

/// The text of one cell, which tells where it was painted.
struct CellText {
    line: usize,
    side: Side,
    text: SharedString,
    runs: Vec<TextRun>,
    selected: Option<Range<usize>>,
    painted: Rc<RefCell<Vec<Painted>>>,
}

type Shaped = Rc<RefCell<Option<Block>>>;

impl Element for CellText {
    type RequestLayoutState = Shaped;
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        _: &mut App,
    ) -> (LayoutId, Shaped) {
        let shaped = Shaped::default();
        let measured = Rc::clone(&shaped);
        let text = self.text.clone();
        let runs = std::mem::take(&mut self.runs);
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        let layout = window.request_measured_layout(style, move |known, available, window, _| {
            let width = known.width.or(match available.width {
                gpui::AvailableSpace::Definite(width) => Some(width),
                _ => None,
            });
            let block = Block::shape(&text, &runs, SIZE, ROW, width, window);
            let wanted = size(width.unwrap_or_else(|| block.width()), block.height());
            *measured.borrow_mut() = Some(block);
            wanted
        });
        (layout, shaped)
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut Shaped,
        _: &mut Window,
        _: &mut App,
    ) {
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        shaped: &mut Shaped,
        (): &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        let Some(block) = shaped.borrow_mut().take() else {
            return;
        };
        if let Some(selected) = &self.selected {
            let color = cx.theme().selection;
            for mut part in block.rectangles(selected) {
                part.origin += bounds.origin;
                window.paint_quad(fill(part, color));
            }
        }
        block.paint(bounds.origin, window, cx);
        self.painted.borrow_mut().push(Painted {
            line: self.line,
            side: self.side,
            bounds,
            block: Rc::new(block),
        });
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell as Count;
    use std::rc::Rc;

    use gpui::{
        AnyElement, App, Modifiers, MouseButton, SharedString, TestAppContext, div, point,
        prelude::*, px,
    };

    use super::{Cell, Line, Lines, LinesEvent, Side, Source, bindings};
    use crate::ui::theme::Theme;

    /// The left side has no second line.
    struct Pairs;

    impl Source for Pairs {
        fn count(&self) -> usize {
            1000
        }

        fn line(&self, at: usize, theme: &Theme) -> Line {
            let cell = |side| Cell {
                text: self.text(at, side).unwrap_or_default(),
                color: theme.body,
                ..Cell::default()
            };
            Line {
                cells: vec![cell(Side::Left), cell(Side::Right)],
                ..Line::default()
            }
        }

        fn text(&self, at: usize, side: Side) -> Option<SharedString> {
            match side {
                Side::Left => (at != 1).then(|| format!("left {at}").into()),
                Side::Right => Some(format!("right {at}").into()),
            }
        }
    }

    #[gpui::test]
    fn what_is_selected_stays_on_its_side(cx: &mut TestAppContext) {
        cx.update(|cx| {
            cx.set_global(Theme::light());
            cx.bind_keys(bindings());
        });
        let (lines, cx) = cx.add_window_view(|_, cx| Lines::new(Rc::new(Pairs), cx));
        cx.simulate_resize(gpui::size(px(800.), px(200.)));
        let none = Modifiers::none();
        cx.simulate_mouse_down(point(px(19.), px(10.)), MouseButton::Left, none);
        cx.simulate_mouse_move(point(px(700.), px(50.)), MouseButton::Left, none);
        cx.simulate_mouse_up(point(px(700.), px(50.)), MouseButton::Left, none);
        cx.simulate_keystrokes("cmd-c");
        let copied = cx.read_from_clipboard().and_then(|item| item.text());
        assert_eq!(copied.as_deref(), Some("left 0\nleft 2"));

        cx.simulate_keystrokes("cmd-a");
        cx.update(|_, cx| {
            let all = lines.read(cx).selected().unwrap_or_default();
            assert!(all.starts_with("left 0\nleft 2\n") && all.ends_with("left 999"));
        });
    }

    /// A note of a person is below each of the first lines.
    struct Tall;

    impl Source for Tall {
        fn count(&self) -> usize {
            100
        }

        fn line(&self, at: usize, theme: &Theme) -> Line {
            Pairs.line(at, theme)
        }

        fn text(&self, at: usize, side: Side) -> Option<SharedString> {
            Pairs.text(at, side)
        }

        fn below(&self, at: usize) -> Option<AnyElement> {
            (at < 10).then(|| div().h(px(900.)).into_any_element())
        }
    }

    #[gpui::test]
    fn a_line_that_is_awaited_comes_onto_the_screen_and_is_told_once(cx: &mut TestAppContext) {
        cx.update(|cx| cx.set_global(Theme::light()));
        let (lines, cx) = cx.add_window_view(|_, cx| Lines::new(Rc::new(Tall), cx));
        let told = Rc::new(Count::new(0));
        let count = told.clone();
        cx.update(|_, cx| {
            let count = move |_, _: &LinesEvent, _: &mut App| count.set(count.get() + 1);
            cx.subscribe(&lines, count).detach();
        });
        lines.update(cx, |lines, cx| {
            lines.scroll_to(9, cx);
            lines.await_line(Some(9), cx);
        });
        cx.run_until_parked();
        assert!(lines.read_with(cx, |lines, _| lines.is_shown(9)));
        assert_eq!(told.get(), 1);
    }
}
