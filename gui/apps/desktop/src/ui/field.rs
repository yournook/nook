//! A field for text of one or of several lines. It works with every input method, because the system
//! sends what is typed to [`EntityInputHandler`], and never as keys.

use std::cell::RefCell;
use std::ops::Range;
use std::rc::Rc;

use gpui::{
    Action, App, Bounds, ClipboardItem, Context, CursorStyle, Element, ElementId,
    ElementInputHandler, Entity, EntityInputHandler, EventEmitter, FocusHandle, Focusable, Font,
    FontWeight, GlobalElementId, Hsla, InspectorElementId, KeyBinding, LayoutId, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, ScrollEvent, SharedString, Style,
    TextRun, UTF16Selection, UnderlineStyle, Window, actions, div, fill, point, prelude::*, px,
    relative, size,
};

use super::block::Block;
use super::buffer::{Buffer, Step, Toward};
use super::fonts;
use super::theme::ActiveTheme as _;

pub(crate) const CONTEXT: &str = "Field";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Action)]
#[action(namespace = field, no_json)]
struct Go {
    toward: Toward,
    step: Step,
    extend: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Action)]
#[action(namespace = field, no_json)]
struct GoRow {
    toward: Toward,
    extend: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Action)]
#[action(namespace = field, no_json)]
struct Delete {
    toward: Toward,
    step: Step,
}

actions!(
    field,
    [
        Enter, NewLine, Submit, SelectAll, Copy, Cut, Paste, Undo, Redo, Characters
    ]
);

#[must_use]
pub fn bindings() -> Vec<KeyBinding> {
    use Step::{Character, Line, Text, Word};
    use Toward::{End, Start};
    let mut bindings = Vec::new();
    for (key, shifted, toward, step) in [
        ("left", "shift-left", Start, Character),
        ("right", "shift-right", End, Character),
        ("alt-left", "shift-alt-left", Start, Word),
        ("alt-right", "shift-alt-right", End, Word),
        ("cmd-left", "shift-cmd-left", Start, Line),
        ("cmd-right", "shift-cmd-right", End, Line),
        ("home", "shift-home", Start, Line),
        ("end", "shift-end", End, Line),
        ("cmd-up", "shift-cmd-up", Start, Text),
        ("cmd-down", "shift-cmd-down", End, Text),
        ("ctrl-b", "shift-ctrl-b", Start, Character),
        ("ctrl-f", "shift-ctrl-f", End, Character),
        ("ctrl-a", "shift-ctrl-a", Start, Line),
        ("ctrl-e", "shift-ctrl-e", End, Line),
    ] {
        let go = move |extend| Go {
            toward,
            step,
            extend,
        };
        bindings.push(KeyBinding::new(key, go(false), Some(CONTEXT)));
        bindings.push(KeyBinding::new(shifted, go(true), Some(CONTEXT)));
    }
    for (key, shifted, toward) in [
        ("up", "shift-up", Start),
        ("down", "shift-down", End),
        ("ctrl-p", "shift-ctrl-p", Start),
        ("ctrl-n", "shift-ctrl-n", End),
    ] {
        let go = move |extend| GoRow { toward, extend };
        bindings.push(KeyBinding::new(key, go(false), Some(CONTEXT)));
        bindings.push(KeyBinding::new(shifted, go(true), Some(CONTEXT)));
    }
    for (key, toward, step) in [
        ("backspace", Start, Character),
        ("shift-backspace", Start, Character),
        ("delete", End, Character),
        ("ctrl-h", Start, Character),
        ("ctrl-d", End, Character),
        ("alt-backspace", Start, Word),
        ("alt-delete", End, Word),
        ("cmd-backspace", Start, Line),
        ("ctrl-k", End, Line),
    ] {
        bindings.push(KeyBinding::new(key, Delete { toward, step }, Some(CONTEXT)));
    }
    bindings.extend([
        KeyBinding::new("enter", Enter, Some(CONTEXT)),
        KeyBinding::new("shift-enter", NewLine, Some(CONTEXT)),
        KeyBinding::new("alt-enter", NewLine, Some(CONTEXT)),
        KeyBinding::new("ctrl-j", NewLine, Some(CONTEXT)),
        KeyBinding::new("cmd-enter", Submit, Some(CONTEXT)),
        KeyBinding::new("cmd-a", SelectAll, Some(CONTEXT)),
        KeyBinding::new("cmd-c", Copy, Some(CONTEXT)),
        KeyBinding::new("cmd-x", Cut, Some(CONTEXT)),
        KeyBinding::new("cmd-v", Paste, Some(CONTEXT)),
        KeyBinding::new("cmd-z", Undo, Some(CONTEXT)),
        KeyBinding::new("cmd-shift-z", Redo, Some(CONTEXT)),
        KeyBinding::new("ctrl-cmd-space", Characters, Some(CONTEXT)),
    ]);
    bindings
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FieldEvent {
    Changed,
    /// The person is done. Never while an input method composes, which keeps its keys.
    Submitted,
}

struct Shown {
    block: Rc<Block>,
    /// Where the first row begins, which is above the field if it is scrolled.
    origin: Point<Pixels>,
    bounds: Bounds<Pixels>,
}

#[expect(
    clippy::struct_excessive_bools,
    reason = "each is about something of its own"
)]
pub struct Field {
    buffer: Buffer,
    focus: FocusHandle,
    placeholder: Box<dyn Fn() -> &'static str>,
    /// The smallest and the largest height. With one row there are no new lines.
    rows: (usize, usize),
    mono: bool,
    size: Pixels,
    enter_submits: bool,
    scroll: Pixels,
    follows_cursor: bool,
    /// Where `up` and `down` want to be, also after a short row.
    column: Option<Pixels>,
    is_dragging: bool,
    shown: Option<Shown>,
}

impl EventEmitter<FieldEvent> for Field {}

impl Field {
    #[must_use]
    /// The `placeholder` is asked for each time that it is drawn, because the language can change.
    pub fn new(placeholder: impl Fn() -> &'static str + 'static, cx: &mut Context<Self>) -> Self {
        Self {
            buffer: Buffer::default(),
            focus: cx.focus_handle(),
            placeholder: Box::new(placeholder),
            rows: (1, 1),
            mono: false,
            size: px(14.),
            enter_submits: true,
            scroll: px(0.),
            follows_cursor: true,
            column: None,
            is_dragging: false,
            shown: None,
        }
    }

    #[must_use]
    pub fn rows(mut self, fewest: usize, most: usize) -> Self {
        self.rows = (fewest, most.max(fewest));
        self
    }

    #[must_use]
    pub fn mono(mut self) -> Self {
        self.mono = true;
        self.size = px(12.5);
        self
    }

    /// `enter` begins a new line, and `cmd-enter` submits.
    #[must_use]
    pub fn enter_is_new_line(mut self) -> Self {
        self.enter_submits = false;
        self
    }

    pub fn set_placeholder(
        &mut self,
        placeholder: impl Fn() -> &'static str + 'static,
        cx: &mut Context<Self>,
    ) {
        self.placeholder = Box::new(placeholder);
        cx.notify();
    }

    #[must_use]
    pub fn text(&self) -> &str {
        self.buffer.text()
    }

    pub fn set_text(&mut self, text: impl Into<String>, cx: &mut Context<Self>) {
        self.buffer = Buffer::new(text);
        self.follows_cursor = true;
        self.column = None;
        cx.emit(FieldEvent::Changed);
        cx.notify();
    }

    fn is_single(&self) -> bool {
        self.rows.1 == 1
    }

    fn font(&self) -> Font {
        if self.mono {
            fonts::mono(FontWeight::NORMAL)
        } else {
            fonts::sans(FontWeight::NORMAL)
        }
    }

    fn row_height(&self) -> Pixels {
        (self.size * 1.5).round()
    }

    fn moved(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.follows_cursor = true;
        window.notify_text_selection_changed(&self.focus);
        cx.notify();
    }

    fn changed(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.follows_cursor = true;
        self.column = None;
        window.notify_text_input_changed(&self.focus);
        cx.emit(FieldEvent::Changed);
        cx.notify();
    }

    fn go(&mut self, go: Go, window: &mut Window, cx: &mut Context<Self>) {
        self.buffer.step(go.toward, go.step, go.extend);
        self.column = None;
        self.moved(window, cx);
    }

    fn go_row(&mut self, go: GoRow, window: &mut Window, cx: &mut Context<Self>) {
        let Some(block) = self.shown.as_ref().map(|shown| Rc::clone(&shown.block)) else {
            return;
        };
        let at = block.place(self.buffer.head());
        let column = *self.column.get_or_insert(at.x);
        let y = match go.toward {
            Toward::Start => at.y - self.row_height() / 2.,
            Toward::End => at.y + self.row_height() * 1.5,
        };
        self.buffer
            .move_to(block.offset_at(point(column, y)), go.extend);
        self.moved(window, cx);
    }

    fn delete(&mut self, delete: Delete, window: &mut Window, cx: &mut Context<Self>) {
        if self.buffer.delete(delete.toward, delete.step) {
            self.changed(window, cx);
        }
    }

    fn enter(&mut self, _: &Enter, window: &mut Window, cx: &mut Context<Self>) {
        if self.enter_submits || self.is_single() {
            self.submit(&Submit, window, cx);
        } else {
            self.new_line(&NewLine, window, cx);
        }
    }

    fn new_line(&mut self, _: &NewLine, window: &mut Window, cx: &mut Context<Self>) {
        if !self.is_single() {
            self.buffer.insert(None, "\n");
            self.changed(window, cx);
        }
    }

    fn submit(&mut self, _: &Submit, window: &mut Window, cx: &mut Context<Self>) {
        // An input method that lets the key through has still not finished its text.
        if self.buffer.marked().is_some() {
            self.unmark_text(window, cx);
        } else {
            cx.emit(FieldEvent::Submitted);
        }
    }

    fn select_all(&mut self, _: &SelectAll, window: &mut Window, cx: &mut Context<Self>) {
        self.buffer.select(0, self.buffer.text().len());
        // The view stays where it is.
        window.notify_text_selection_changed(&self.focus);
        cx.notify();
    }

    fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        if !self.buffer.selected().is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(self.buffer.selected().to_owned()));
        }
    }

    fn cut(&mut self, _: &Cut, window: &mut Window, cx: &mut Context<Self>) {
        if !self.buffer.selected().is_empty() {
            self.copy(&Copy, window, cx);
            self.buffer.insert(None, "");
            self.changed(window, cx);
        }
    }

    fn paste_text(&mut self, _: &Paste, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            self.buffer.insert(None, &self.allowed(&text));
            self.changed(window, cx);
        }
    }

    fn undo(&mut self, _: &Undo, window: &mut Window, cx: &mut Context<Self>) {
        if self.buffer.undo() {
            self.changed(window, cx);
        }
    }

    fn redo(&mut self, _: &Redo, window: &mut Window, cx: &mut Context<Self>) {
        if self.buffer.redo() {
            self.changed(window, cx);
        }
    }

    fn allowed(&self, text: &str) -> String {
        let text = text.replace("\r\n", "\n").replace('\r', "\n");
        if self.is_single() {
            text.trim().replace('\n', " ")
        } else {
            text
        }
    }

    fn offset_at(&self, position: Point<Pixels>) -> usize {
        let shown = self.shown.as_ref();
        shown.map_or(0, |shown| shown.block.offset_at(position - shown.origin))
    }

    fn mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        cx.stop_propagation();
        let at = self.offset_at(event.position);
        match event.click_count {
            2 => {
                let word = self.buffer.word_at(at);
                self.buffer.select(word.start, word.end);
            }
            3.. => {
                let line = self.buffer.line_at(at);
                self.buffer.select(line.start, line.end);
            }
            _ => {
                self.buffer.move_to(at, event.modifiers.shift);
                self.is_dragging = true;
            }
        }
        self.column = None;
        self.moved(window, cx);
    }

    fn mouse_moved(&mut self, event: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_dragging && event.dragging() {
            self.buffer.move_to(self.offset_at(event.position), true);
            self.moved(window, cx);
        }
    }

    fn mouse_up(&mut self, _: &MouseUpEvent, _: &mut Window, _: &mut Context<Self>) {
        self.is_dragging = false;
    }

    fn wheel(&mut self, event: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(shown) = &self.shown else {
            return;
        };
        let most = (shown.block.height() - shown.bounds.size.height).max(px(0.));
        let to = (self.scroll - event.delta.pixel_delta(self.row_height()).y).clamp(px(0.), most);
        if most > px(0.) {
            cx.stop_propagation();
        }
        if to != self.scroll {
            self.scroll = to;
            self.follows_cursor = false;
            cx.notify();
        }
    }

    fn range_from_utf16(&self, range: &Range<usize>) -> Range<usize> {
        self.buffer.from_utf16(range.start)..self.buffer.from_utf16(range.end)
    }

    fn range_to_utf16(&self, range: &Range<usize>) -> Range<usize> {
        self.buffer.to_utf16(range.start)..self.buffer.to_utf16(range.end)
    }
}

impl EntityInputHandler for Field {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        adjusted: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let range = self.range_from_utf16(&range);
        *adjusted = Some(self.range_to_utf16(&range));
        self.buffer.text().get(range).map(str::to_owned)
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: self.range_to_utf16(&self.buffer.selection()),
            reversed: self.buffer.is_reversed(),
        })
    }

    fn set_selected_text_range(
        &mut self,
        range: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = self.range_from_utf16(&range);
        self.buffer.select(range.start, range.end);
        self.moved(window, cx);
    }

    fn text_length_utf16(&mut self, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        Some(self.buffer.to_utf16(self.buffer.text().len()))
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.buffer
            .marked()
            .map(|range| self.range_to_utf16(&range))
    }

    fn unmark_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.buffer.unmark();
        window.notify_text_input_changed(&self.focus);
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = range.map(|range| self.range_from_utf16(&range));
        self.buffer.insert(range, text);
        self.changed(window, cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        selection: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use super::buffer::from_utf16;
        let range = range.map(|range| self.range_from_utf16(&range));
        let selection = selection.map(|it| from_utf16(text, it.start)..from_utf16(text, it.end));
        self.buffer.compose(range, text, selection);
        self.changed(window, cx);
    }

    /// Where the system puts the candidates.
    fn bounds_for_range(
        &mut self,
        range: Range<usize>,
        _: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let range = self.range_from_utf16(&range);
        let shown = self.shown.as_ref()?;
        let first = shown.block.rectangles(&range).into_iter().next();
        let mut bounds = first.unwrap_or_else(|| {
            Bounds::new(
                shown.block.place(range.start),
                size(px(1.), self.row_height()),
            )
        });
        bounds.origin += shown.origin;
        Some(bounds)
    }

    fn character_index_for_point(
        &mut self,
        position: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        Some(self.buffer.to_utf16(self.offset_at(position)))
    }
}

impl Focusable for Field {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Field {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("field")
            .role(if self.is_single() {
                gpui::Role::TextInput
            } else {
                gpui::Role::MultilineTextInput
            })
            .aria_label((self.placeholder)())
            .w_full()
            .key_context(CONTEXT)
            .track_focus(&self.focus)
            .cursor(CursorStyle::IBeam)
            .on_action(cx.listener(|it, go: &Go, window, cx| it.go(*go, window, cx)))
            .on_action(cx.listener(|it, go: &GoRow, window, cx| it.go_row(*go, window, cx)))
            .on_action(cx.listener(|it, what: &Delete, window, cx| it.delete(*what, window, cx)))
            .on_action(cx.listener(Self::enter))
            .on_action(cx.listener(Self::new_line))
            .on_action(cx.listener(Self::submit))
            .on_action(cx.listener(Self::select_all))
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::cut))
            .on_action(cx.listener(Self::paste_text))
            .on_action(cx.listener(Self::undo))
            .on_action(cx.listener(Self::redo))
            .on_action(|_: &Characters, window, _| window.show_character_palette())
            .on_mouse_down(MouseButton::Left, cx.listener(Self::mouse_down))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::mouse_up))
            .on_scroll(cx.listener(Self::wheel))
            .child(FieldText { field: cx.entity() })
    }
}

/// The text with its cursor, its selection, and a line under what is being composed.
struct FieldText {
    field: Entity<Field>,
}

impl Field {
    fn shape(&self, width: Option<Pixels>, color: Hsla, dim: Hsla, window: &Window) -> Block {
        let run = |len, color, underline| TextRun {
            len,
            font: self.font(),
            color,
            background_color: None,
            underline,
            strikethrough: None,
        };
        let (text, runs) = if self.buffer.text().is_empty() {
            let text = SharedString::from((self.placeholder)());
            let runs = vec![run(text.len(), dim, None)];
            (text, runs)
        } else {
            let text = self.buffer.text();
            let marked = self.buffer.marked().unwrap_or(0..0);
            let under = UnderlineStyle {
                thickness: px(1.),
                color: Some(color),
                wavy: false,
            };
            let runs = vec![
                run(marked.start, color, None),
                run(marked.len(), color, Some(under)),
                run(text.len() - marked.end, color, None),
            ];
            (SharedString::from(text.to_owned()), runs)
        };
        Block::shape(&text, &runs, self.size, self.row_height(), width, window)
    }
}

type Shaped = Rc<RefCell<Option<Rc<Block>>>>;

impl Element for FieldText {
    type RequestLayoutState = Shaped;
    type PrepaintState = Option<Shown>;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    #[expect(clippy::cast_precision_loss, reason = "a field has few rows")]
    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        _: &mut App,
    ) -> (LayoutId, Shaped) {
        let shaped = Shaped::default();
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        let measured = Rc::clone(&shaped);
        let entity = self.field.clone();
        let layout = window.request_measured_layout(style, move |known, available, window, cx| {
            let field = entity.read(cx);
            let width = known.width.or(match available.width {
                gpui::AvailableSpace::Definite(width) => Some(width),
                _ => None,
            });
            let wrap = width.filter(|_| !field.is_single());
            let theme = cx.theme();
            let block = field.shape(wrap, theme.ink, theme.dim, window);
            let (fewest, most) = field.rows;
            let row = field.row_height();
            let height = block.height().clamp(row * fewest as f32, row * most as f32);
            let wanted = size(width.unwrap_or_else(|| block.width()), height);
            *measured.borrow_mut() = Some(Rc::new(block));
            wanted
        });
        (layout, shaped)
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        shaped: &mut Shaped,
        _: &mut Window,
        cx: &mut App,
    ) -> Option<Shown> {
        let block = shaped.borrow_mut().take()?;
        self.field.update(cx, |field, _| {
            let most = (block.height() - bounds.size.height).max(px(0.));
            let cursor = block.place(field.buffer.head());
            if field.follows_cursor {
                let lowest = cursor.y + field.row_height() - bounds.size.height;
                field.scroll = field.scroll.min(cursor.y).max(lowest);
            }
            field.scroll = field.scroll.clamp(px(0.), most);
            // One long line goes to the left as far as the cursor needs it.
            let left = if field.is_single() {
                (cursor.x + px(2.) - bounds.size.width).max(px(0.))
            } else {
                px(0.)
            };
            Some(Shown {
                block,
                origin: bounds.origin - point(left, field.scroll),
                bounds,
            })
        })
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut Shaped,
        shown: &mut Option<Shown>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let Some(shown) = shown.take() else {
            return;
        };
        let field = self.field.read(cx);
        let focus = field.focus.clone();
        let is_focused = focus.is_focused(window);
        let is_empty = field.buffer.text().is_empty();
        let selection = field.buffer.selection();
        let head = field.buffer.head();
        let row = field.row_height();
        let is_dragging = field.is_dragging;
        let (ink, chosen) = (cx.theme().ink, cx.theme().selection);
        window.handle_input(
            &focus,
            ElementInputHandler::new(bounds, self.field.clone()),
            cx,
        );
        let clip = gpui::ContentMask {
            // The cursor may stand at the very edge.
            bounds: bounds.extend(gpui::Edges {
                left: px(1.),
                right: px(2.),
                ..gpui::Edges::default()
            }),
        };
        window.with_content_mask(Some(clip), |window| {
            if !selection.is_empty() {
                for mut part in shown.block.rectangles(&selection) {
                    part.origin += shown.origin;
                    window.paint_quad(fill(part, chosen));
                }
            }
            shown.block.paint(shown.origin, window, cx);
            if is_focused && selection.is_empty() {
                let at = if is_empty {
                    point(px(0.), px(0.))
                } else {
                    shown.block.place(head)
                };
                let place = shown.origin + at - point(px(0.5), px(0.));
                window.paint_quad(fill(
                    Bounds::new(place + point(px(0.), px(2.)), size(px(1.5), row - px(4.))),
                    ink,
                ));
            }
        });
        if is_dragging {
            // Also outside of the field.
            let entity = self.field.clone();
            window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                if phase.capture() {
                    entity.update(cx, |field, cx| field.mouse_moved(event, window, cx));
                }
            });
        }
        self.field.update(cx, |field, _| field.shown = Some(shown));
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use gpui::{
        ClipboardItem, Entity, EntityInputHandler as _, Focusable as _, TestAppContext,
        VisualTestContext,
    };

    use super::{Field, FieldEvent, bindings};
    use crate::ui::theme::Theme;

    type Heard = Rc<RefCell<Vec<String>>>;

    fn open(
        cx: &mut TestAppContext,
        build: impl FnOnce(Field) -> Field,
    ) -> (Entity<Field>, Heard, &mut VisualTestContext) {
        cx.update(|cx| {
            cx.set_global(Theme::light());
            cx.bind_keys(bindings());
        });
        let (field, cx) = cx.add_window_view(|_, cx| build(Field::new(|| "Say it", cx)));
        let heard = Heard::default();
        let tell = Rc::clone(&heard);
        cx.update(|window, cx| {
            window.focus(&field.focus_handle(cx), cx);
            let submitted = move |field: Entity<Field>, event: &FieldEvent, cx: &mut gpui::App| {
                if *event == FieldEvent::Submitted {
                    tell.borrow_mut().push(field.read(cx).text().to_owned());
                }
            };
            cx.subscribe(&field, submitted).detach();
        });
        cx.run_until_parked();
        (field, heard, cx)
    }

    #[gpui::test]
    fn enter_that_ends_a_composition_does_not_submit(cx: &mut TestAppContext) {
        let (field, heard, cx) = open(cx, |field| field.rows(2, 5));
        let compose = |text: &str, cx: &mut VisualTestContext| {
            cx.update(|window, cx| {
                field.update(cx, |field, cx| {
                    field.replace_and_mark_text_in_range(None, text, None, window, cx);
                });
            });
        };
        compose("にほん", cx);
        cx.simulate_keystrokes("enter");
        assert!(heard.borrow().is_empty());
        compose("ご", cx);
        cx.update(|window, cx| {
            field.update(cx, |field, cx| {
                field.replace_text_in_range(None, "語", window, cx);
            });
        });
        cx.simulate_keystrokes("enter");
        assert_eq!(*heard.borrow(), ["にほん語"]);
    }

    #[gpui::test]
    fn a_new_line_is_shift_and_enter(cx: &mut TestAppContext) {
        let (field, heard, cx) = open(cx, |field| field.rows(2, 5));
        cx.simulate_input("one");
        cx.simulate_keystrokes("shift-enter");
        cx.simulate_input("two");
        cx.simulate_keystrokes("up X cmd-enter");
        assert_eq!(*heard.borrow(), ["oneX\ntwo"]);
        cx.simulate_keystrokes("cmd-a backspace");
        cx.update(|_, cx| assert_eq!(field.read(cx).text(), ""));
    }

    #[gpui::test]
    fn one_row_takes_no_new_line_from_the_clipboard(cx: &mut TestAppContext) {
        let (field, _, cx) = open(cx, |field| field);
        cx.write_to_clipboard(ClipboardItem::new_string("a\r\nb\n".to_owned()));
        cx.simulate_keystrokes("cmd-v");
        cx.update(|_, cx| assert_eq!(field.read(cx).text(), "a b"));
    }
}
