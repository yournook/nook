//! A conversation as a chat: what was said, what the agent asks, and where the person writes.

use std::collections::HashSet;
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    AnyElement, App, AppContext as _, ClipboardItem, Context, Div, Entity, EventEmitter,
    FocusHandle, Focusable, FollowMode, Font, FontWeight, HighlightStyle, ListAlignment,
    ListOffset, ListState, MouseButton, Render, ScrollHandle, SharedString, StyledText,
    Subscription, Window, div, list, prelude::*, px,
};
use nook_app_model::chat::markdown::{self, Block, Look, Span};
use nook_app_model::chat::{Asks, ChatStand, Choice, Help, Part, Press, Row, Step};
use nook_app_model::talk::{self as model, Whom};
use nook_words::say;

use crate::nook::Nook;
use crate::shell;
use crate::ui::button::button;
use crate::ui::field::{Field, FieldEvent};
use crate::ui::fonts;
use crate::ui::scrollbar::scrollbar;
use crate::ui::sheet::well;
use crate::ui::theme::{ActiveTheme as _, Theme};
use crate::ui::words::{in_words, mono, strong, words};

const SIZE: f32 = 14.;
/// For each list or quote that a text is in.
const STEP: f32 = 18.;

pub(super) enum ChatEvent {
    /// The person wants to see the terminal.
    Terminal,
}

pub(super) struct Chat {
    whom: Whom,
    model: Arc<model::Talk>,
    stand: Option<ChatStand>,
    rows: Vec<Row>,
    /// That of the rows.
    version: u64,
    /// The rows of which each step is shown.
    opened: HashSet<usize>,
    /// What is before the first row, the rows, and what is after the last one.
    list: ListState,
    /// What the agent asks about, above the buttons.
    asked: ScrollHandle,
    field: Entity<Field>,
    /// The text that was sent last.
    sent: String,
    _subscription: Subscription,
}

impl EventEmitter<ChatEvent> for Chat {}

impl Chat {
    pub(super) fn new(
        whom: Whom,
        model: Arc<model::Talk>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let written = Nook::read(cx).message(&whom).to_owned();
        let field = cx.new(|cx| {
            let mut field = Field::new(|| "", cx).rows(1, 8);
            field.set_text(written, cx);
            field
        });
        let list = ListState::new(2, ListAlignment::Top, px(400.));
        list.set_follow_mode(FollowMode::Tail);
        let sends = cx.subscribe_in(&field, window, |chat, _, event, _, cx| match event {
            FieldEvent::Submitted => chat.say(false, cx),
            FieldEvent::Changed => {
                let (whom, text) = (chat.whom.clone(), chat.written(cx).to_owned());
                Nook::of(cx).update(cx, |nook, _| nook.keep_message(whom, text));
                cx.notify();
            }
        });
        Self {
            whom,
            model,
            stand: None,
            rows: Vec::new(),
            version: 0,
            opened: HashSet::new(),
            list,
            asked: ScrollHandle::new(),
            field,
            sent: String::new(),
            _subscription: sends,
        }
    }

    pub(super) fn written<'a>(&self, cx: &'a App) -> &'a str {
        self.field.read(cx).text()
    }

    pub(super) fn scroll_by(&self, rows: isize) {
        #[expect(clippy::cast_precision_loss, reason = "a screen has few rows")]
        let distance = (rows.clamp(-100_000, 100_000) as f32) * -20.;
        self.list.scroll_by(px(distance));
    }

    /// Shows what there is now.
    pub(super) fn look(&mut self, stand: ChatStand, cx: &mut Context<Self>) {
        let before = self.stand.replace(stand);
        let stand = self.stand.as_ref();
        let asked = |stand: Option<&ChatStand>| {
            let asks = stand?.asks.as_ref()?;
            Some((asks.id.clone(), asks.step.clone()))
        };
        if asked(before.as_ref()) != asked(stand) {
            self.asked.set_offset(gpui::Point::default());
        }
        let sent = |stand: Option<&ChatStand>| stand.map(|it| it.field.sent);
        if before.is_some() && sent(before.as_ref()) != sent(stand) {
            self.empty(cx);
        }
        let news = self.model.chat_rows(self.version);
        self.version = news.version;
        self.take(news.keeps, news.rows);
        let hint = self.stand.as_ref().map_or("", |stand| stand.field.hint);
        self.field
            .update(cx, |field, cx| field.set_placeholder(move || hint, cx));
        cx.notify();
    }

    fn take(&mut self, keeps: usize, rows: Vec<Row>) {
        let (before, after) = (self.rows.len(), keeps + rows.len());
        // Earlier rows come with all the others, and those that were there stay where they are.
        let earlier = if keeps == 0 && before > 0 {
            after.saturating_sub(before)
        } else {
            0
        };
        if earlier > 0 {
            self.opened = self.opened.iter().map(|at| at + earlier).collect();
            let top = self.list.logical_scroll_top();
            self.list.splice(1..1, earlier);
            if top.item_ix == 0 {
                self.list.scroll_to(ListOffset {
                    item_ix: 1 + earlier,
                    offset_in_item: px(0.),
                });
            }
        } else {
            self.opened.retain(|at| *at < keeps);
            self.list.splice(keeps + 1..before + 1, rows.len());
        }
        self.rows.truncate(keeps);
        self.rows.extend(rows);
        // What is before and after them can have changed too.
        self.list.remeasure_items(0..1);
        self.list.remeasure_items(after + 1..after + 2);
    }

    /// The agent has the text. What the person wrote after it stays.
    fn empty(&mut self, cx: &mut Context<Self>) {
        let sent = std::mem::take(&mut self.sent);
        self.field.update(cx, |field, cx| {
            if let Some(left) = field.text().strip_prefix(&sent) {
                let left = left.to_owned();
                field.set_text(left, cx);
            }
        });
    }

    fn say(&mut self, erase: bool, cx: &mut Context<Self>) {
        let Some(stand) = &self.stand else {
            return;
        };
        if !stand.field.can_send {
            return;
        }
        self.written(cx).clone_into(&mut self.sent);
        let answers = stand.field.answers.as_deref();
        self.model.say(&self.sent, answers, erase);
        self.list.set_follow_mode(FollowMode::Tail);
    }

    fn press(&mut self, question: &str, press: Press, cx: &mut Context<Self>) {
        if press == Press::Terminal {
            cx.emit(ChatEvent::Terminal);
        } else {
            let written = self.written(cx).to_owned();
            self.model.press(question, press, &written);
            if press == Press::No {
                self.sent = written;
            }
        }
    }

    fn item(&self, at: usize, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let content = if at == 0 {
            self.before_rows(cx)
        } else if let Some(row) = self.rows.get(at - 1) {
            Some(self.row(at - 1, row, &theme, cx))
        } else {
            self.after_rows(&theme)
        };
        div()
            .w_full()
            .px(px(18.))
            .children(content.map(|it| div().w_full().pb(px(14.)).child(it)))
            .into_any_element()
    }

    fn before_rows(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.stand.as_ref().filter(|it| it.has_earlier)?;
        let earlier = button("earlier", say!("Show earlier"))
            .quiet()
            .on_click(cx.listener(|chat, _, _, _| chat.model.show_earlier()));
        let line = div().flex().justify_center().child(earlier);
        Some(line.into_any_element())
    }

    fn after_rows(&self, theme: &Theme) -> Option<AnyElement> {
        let stand = self.stand.as_ref()?;
        let waiting = { stand.waiting.iter() }.map(|text| said(text, theme).opacity(0.6));
        let says = { stand.says }.map(|says| words(says, 13., theme.muted));
        let is_empty = stand.waiting.is_empty() && stand.says.is_none();
        let all = div().flex().flex_col().gap(px(10.));
        (!is_empty).then(|| all.children(waiting).children(says).into_any_element())
    }

    fn row(&self, at: usize, row: &Row, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        match row {
            Row::Person { text } => said(text, theme).into_any_element(),
            Row::Agent { blocks } => with_copy(
                format!("answer {at}"),
                blocks_of(at, blocks, theme),
                markdown::to_copy(blocks),
            )
            .into_any_element(),
            Row::Did { says, steps } => self.did(at, says, steps, theme, cx).into_any_element(),
            Row::Answered { question, answer } => div()
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(words(question.clone(), 13., theme.muted))
                .child(words(answer.clone(), SIZE, theme.ink))
                .into_any_element(),
            Row::Planned { says, blocks } => div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .p(px(14.))
                .rounded(px(8.))
                .border_1()
                .border_color(theme.line)
                .child(words(*says, 12.5, theme.muted))
                .child(blocks_of(at, blocks, theme))
                .into_any_element(),
            Row::NotShown { says } => words(*says, 13., theme.dim).into_any_element(),
        }
    }

    fn did(
        &self,
        at: usize,
        says: &str,
        steps: &[Step],
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Div {
        let is_open = self.opened.contains(&at);
        let sign = if is_open { "▾" } else { "▸" };
        let head = div()
            .id(("did", at))
            .role(gpui::Role::Button)
            .aria_label(SharedString::from(says.to_owned()))
            .flex()
            .gap(px(8.))
            .cursor_pointer()
            .child(mono(sign, 11.5, theme.dim).flex_none())
            .child(mono(says.to_owned(), 11.5, theme.muted).truncate())
            .on_click(cx.listener(move |chat, _, _, cx| {
                if !chat.opened.remove(&at) {
                    chat.opened.insert(at);
                }
                chat.list.remeasure_items(at + 1..at + 2);
                cx.notify();
            }));
        let steps = is_open.then(|| {
            let steps = steps.iter().map(|step| {
                let says = { step.says }.map(|says| words(says, 12., theme.red).flex_none());
                let text = mono(step.text.clone(), 11.5, theme.body).truncate();
                div().flex().gap(px(10.)).child(text).children(says)
            });
            div()
                .flex()
                .flex_col()
                .gap(px(3.))
                .pl(px(18.))
                .children(steps)
        });
        div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(head)
            .children(steps)
    }

    fn asks(&self, asks: &Asks, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let parts = asks.parts.iter().enumerate().map(|(at, part)| match part {
            Part::Text(text) => words(text.clone(), SIZE, theme.body).into_any_element(),
            Part::Code(text) => code(text, theme).into_any_element(),
            Part::Detail(name, text) => div()
                .flex()
                .gap(px(10.))
                .child(words(name.clone(), 12.5, theme.muted).flex_none())
                .child(words(text.clone(), 12.5, theme.body).flex_1())
                .into_any_element(),
            Part::Blocks(blocks) => blocks_of(at, blocks, theme).into_any_element(),
        });
        let choices = { asks.choices.iter().enumerate() }
            .map(|(at, choice)| Self::choice(asks, at, choice, theme, cx));
        let choices: Vec<_> = choices.collect();
        let buttons = asks.buttons.iter().enumerate().map(|(at, it)| {
            let (id, press) = (asks.id.clone(), it.press);
            let button = button(("press", at), it.label).main(it.is_main);
            let button = button.on_click(cx.listener(move |chat, _, _, cx| {
                chat.press(&id, press, cx);
            }));
            let about = it.about.clone().map(|about| words(about, 11.5, theme.dim));
            div()
                .flex()
                .flex_col()
                .max_w_full()
                .gap(px(3.))
                .child(div().flex().child(button))
                .children(about)
        });
        div()
            .flex()
            .flex_col()
            .min_h_0()
            .mx(px(12.))
            .rounded(px(10.))
            .border_1()
            .border_color(theme.yellow_line)
            .bg(theme.panel)
            .child(
                div()
                    .flex()
                    .flex_none()
                    .gap(px(10.))
                    .px(px(14.))
                    .pt(px(12.))
                    .child(strong(asks.title.clone(), SIZE, theme.ink).flex_1())
                    .children({ asks.step.clone() }.map(|step| mono(step, 11.5, theme.muted))),
            )
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_col()
                    .min_h_0()
                    .child(
                        div()
                            .id("asked")
                            .track_scroll(&self.asked)
                            .flex()
                            .flex_col()
                            .min_h_0()
                            .overflow_y_scroll()
                            .gap(px(8.))
                            .px(px(14.))
                            .py(px(10.))
                            .children(parts)
                            .children(choices),
                    )
                    .child(scrollbar("scrollbar of asked", &self.asked, Rc::new([]))),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .flex_wrap()
                    .gap(px(10.))
                    .px(px(14.))
                    .pb(px(12.))
                    .children({ asks.says }.map(|says| words(says, 13., theme.muted).w_full()))
                    .children(buttons),
            )
    }

    fn choice(
        asks: &Asks,
        at: usize,
        choice: &Choice,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = asks.id.clone();
        let sign = match (asks.several, choice.is_picked) {
            (true, true) => "☑",
            (true, false) => "☐",
            (false, true) => "●",
            (false, false) => "○",
        };
        let hovered = theme.card_hover;
        let about =
            (!choice.about.is_empty()).then(|| words(choice.about.clone(), 12.5, theme.muted));
        div()
            .id(("choice", at))
            .role(gpui::Role::Button)
            .aria_label(SharedString::from(choice.label.clone()))
            .flex()
            .gap(px(10.))
            .px(px(10.))
            .py(px(7.))
            .rounded(px(8.))
            .border_1()
            .border_color(if choice.is_picked {
                theme.ink
            } else {
                theme.line
            })
            .cursor_pointer()
            .hover(move |it| it.bg(hovered))
            .child(words(sign, SIZE, theme.ink).flex_none())
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(words(choice.label.clone(), SIZE, theme.ink))
                    .children(about),
            )
            .on_click(cx.listener(move |chat, _, _, cx| chat.press(&id, Press::Choice(at), cx)))
            .into_any_element()
    }

    /// What became of the last press or text, where it was done.
    fn notice(stand: &ChatStand, theme: &Theme, cx: &mut Context<Self>) -> Option<Div> {
        let notice = stand.notice.as_ref()?;
        let help = match notice.help {
            Help::None => None,
            Help::Terminal => Some(
                button("help", say!("Show the terminal"))
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(ChatEvent::Terminal))),
            ),
            Help::Erase => Some(
                button("help", say!("Erase it and send"))
                    .on_click(cx.listener(|chat, _, _, cx| chat.say(true, cx))),
            ),
        };
        Some(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(12.))
                .px(px(18.))
                .child(words(notice.says.clone(), 13., theme.body).flex_1())
                .children(help.map(|help| help.height(px(28.)))),
        )
    }

    fn writing(&self, stand: &ChatStand, cx: &mut Context<Self>) -> Div {
        let can_send = stand.field.can_send && !self.written(cx).trim().is_empty();
        let stop = stand.can_break_off.then(|| {
            button("interrupt", say!("Interrupt")).on_click(cx.listener(|chat, _, _, cx| {
                let model = Arc::clone(&chat.model);
                cx.background_spawn(async move { model.break_off() })
                    .detach();
            }))
        });
        div()
            .flex()
            .flex_none()
            .items_end()
            .gap(px(10.))
            .px(px(12.))
            .pb(px(12.))
            .child(well(self.field.clone(), cx).bg(cx.theme().panel).flex_1())
            .children(stop)
            .child(
                button("send", stand.field.button)
                    .main(can_send && stand.asks.is_none())
                    .disabled(!can_send)
                    .on_click(cx.listener(|chat, _, _, cx| chat.say(false, cx))),
            )
    }
}

#[cfg(test)]
impl Chat {
    pub(super) fn count(&self) -> usize {
        assert_eq!(self.list.item_count(), self.rows.len() + 2);
        self.rows.len()
    }

    pub(super) fn open_row(&mut self, at: usize) {
        self.opened.insert(at);
    }

    pub(super) fn opened(&self) -> Vec<usize> {
        self.opened.iter().copied().collect()
    }
}

impl Focusable for Chat {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.field.focus_handle(cx)
    }
}

impl Render for Chat {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let typing = self.field.focus_handle(cx);
        let all = div().flex().flex_col().size_full().gap(px(10.));
        // Whoever presses an answer and writes on has not left the field. Else each letter is a key.
        let all = all.on_mouse_down(MouseButton::Left, move |_, window, cx| {
            window.focus(&typing, cx);
            window.prevent_default();
        });
        let Some(stand) = self.stand.clone() else {
            return all;
        };
        let rows = list(
            self.list.clone(),
            cx.processor(|chat, at, _, cx| chat.item(at, cx)),
        );
        let asks = stand.asks.as_ref().map(|asks| {
            // What was said before stays in sight.
            self.asks(asks, &theme, cx).max_h(gpui::relative(0.65))
        });
        all.child(
            div()
                .relative()
                .flex_1()
                .min_h(px(60.))
                .child(rows.size_full())
                .child(scrollbar("rows", &self.list, Rc::new([]))),
        )
        .children(asks)
        .children(Self::notice(&stand, &theme, cx))
        .child(self.writing(&stand, cx))
    }
}

/// What the person said.
fn said(text: &str, theme: &Theme) -> Div {
    let text = words(text.to_owned(), SIZE, theme.ink);
    let text = text
        .px(px(13.))
        .py(px(8.))
        .rounded(px(10.))
        .bg(theme.chosen);
    div().flex().justify_end().pl(px(60.)).child(text)
}

fn blocks_of(at: usize, blocks: &[Block], theme: &Theme) -> Div {
    let blocks = blocks.iter().enumerate().map(|(part, block)| match block {
        Block::Text {
            look,
            depth,
            marker,
            spans,
        } => {
            let color = match look {
                Look::Body => theme.body,
                Look::Heading => theme.ink,
                Look::Quote => theme.muted,
            };
            let text = in_words(styled(spans, *look, theme), SIZE, color).flex_1();
            // As in the blocks of code, two characters never look like another one.
            let text = text.font(Font {
                features: fonts::mono(FontWeight::NORMAL).features,
                ..fonts::sans(FontWeight::NORMAL)
            });
            let marker = { marker.clone() }.map(|it| {
                let it = words(it, SIZE, theme.muted);
                it.flex_none().min_w(px(14.))
            });
            inside(*depth).gap(px(8.)).children(marker).child(text)
        }
        Block::Code { depth, text } => {
            let id = SharedString::from(format!("code {at} {part}"));
            inside(*depth).child(with_copy(id, code(text, theme), text.clone()).flex_1())
        }
        Block::Rule => div().h(px(1.)).w_full().bg(theme.line),
    });
    div()
        .flex()
        .flex_col()
        .min_w_0()
        .gap(px(8.))
        .children(blocks)
}

#[expect(clippy::cast_precision_loss, reason = "nobody writes so many lists")]
fn inside(depth: usize) -> Div {
    div().flex().min_w_0().pl(px(depth.min(8) as f32 * STEP))
}

fn styled(spans: &[Span], look: Look, theme: &Theme) -> StyledText {
    let text: String = spans.iter().map(|span| span.text.as_str()).collect();
    let mut at = 0;
    let places = spans.iter().map(|span| {
        let from = at;
        at += span.text.len();
        (from..at, span)
    });
    let places: Vec<(Range<usize>, &Span)> = places.collect();
    let looks = places.iter().map(|(place, span)| {
        let is_strong = span.is_strong || look == Look::Heading;
        let look = HighlightStyle {
            // The font has no italic.
            font_weight: match (is_strong, span.is_emphasized) {
                (true, _) => Some(FontWeight::SEMIBOLD),
                (false, true) => Some(FontWeight::MEDIUM),
                (false, false) => None,
            },
            background_color: span.is_code.then_some(theme.chosen),
            ..HighlightStyle::default()
        };
        (place.clone(), look)
    });
    let mono = fonts::mono(FontWeight::NORMAL).family;
    let codes = { places.iter() }.filter(|(_, span)| span.is_code);
    let codes = codes.map(|(place, _)| (place.clone(), mono.clone()));
    StyledText::new(text)
        .with_highlights(looks.collect::<Vec<_>>())
        .with_font_family_overrides(codes.collect::<Vec<_>>())
}

fn code(text: &str, theme: &Theme) -> Div {
    let text = mono(text.to_owned(), 12., theme.body).whitespace_normal();
    let text = text.px(px(12.)).py(px(9.)).rounded(px(8.));
    text.w_full()
        .bg(theme.code)
        .border_1()
        .border_color(theme.line)
}

/// The mouse shows a button that copies the `text`.
fn with_copy(id: impl Into<SharedString>, shown: Div, text: String) -> Div {
    let id = id.into();
    let copy = button(id.clone(), say!("Copy"))
        .height(px(24.))
        .on_click(move |_, window, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
            shell::say(say!("Copied to the clipboard."), window, cx);
        });
    let copy = div().absolute().top_0().right_0().child(copy);
    div()
        .relative()
        .min_w_0()
        .group(id.clone())
        .child(shown)
        .child(copy.invisible().group_hover(id, Styled::visible))
}
