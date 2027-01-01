//! One of several, which are listed under it while it is open.

use std::rc::Rc;

use gpui::{App, IntoElement, RenderOnce, SharedString, Window, deferred, div, prelude::*, px};

use super::sheet::lift;
use super::theme::ActiveTheme as _;
use super::words::{line, medium};

#[derive(Clone, Debug, Default)]
pub struct Choice {
    pub name: SharedString,
    /// In quiet letters beside it.
    pub about: SharedString,
}

/// Opens the list, or closes it, or takes the one at this place.
#[derive(Clone, Copy, Debug)]
pub enum Picked {
    Opened(bool),
    One(usize),
}

type OnPick = Rc<dyn Fn(Picked, &mut Window, &mut App)>;

#[derive(IntoElement)]
pub struct Pick {
    id: &'static str,
    choices: Vec<Choice>,
    chosen: usize,
    is_open: bool,
    on_pick: OnPick,
}

#[must_use]
pub fn pick(
    id: &'static str,
    choices: Vec<Choice>,
    chosen: usize,
    is_open: bool,
    on_pick: impl Fn(Picked, &mut Window, &mut App) + 'static,
) -> Pick {
    Pick {
        id,
        choices,
        chosen,
        is_open,
        on_pick: Rc::new(on_pick),
    }
}

impl RenderOnce for Pick {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme().clone();
        let ground = if theme.is_dark {
            theme.card_hover
        } else {
            theme.card
        };
        let (is_open, on_pick) = (self.is_open, self.on_pick);
        let row = |choice: &Choice| {
            div()
                .flex()
                .flex_1()
                .min_w_0()
                .items_center()
                .gap(px(10.))
                .child(medium(choice.name.clone(), 14., theme.ink).flex_none())
                .child(line(choice.about.clone(), 12.5, theme.muted))
        };
        let shown = self.choices.get(self.chosen).map(row);
        let list = is_open.then(|| {
            let rows = self.choices.iter().enumerate().map(|(at, choice)| {
                let on_pick = Rc::clone(&on_pick);
                let hovered = theme.card_hover;
                div()
                    .id((self.id, at))
                    .flex()
                    .flex_none()
                    .px(px(12.))
                    .py(px(7.))
                    .rounded(px(7.))
                    .cursor_pointer()
                    .when(at == self.chosen, |it| it.bg(hovered))
                    .hover(move |style| style.bg(hovered))
                    .child(row(choice))
                    .on_click(move |_, window, cx| on_pick(Picked::One(at), window, cx))
            });
            let close = Rc::clone(&on_pick);
            let list = div()
                .id("choices")
                .occlude()
                .absolute()
                .top(px(40.))
                .left_0()
                .right_0()
                .max_h(px(260.))
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .p(px(5.))
                .rounded(px(10.))
                .bg(if theme.is_dark {
                    theme.chosen
                } else {
                    theme.panel
                })
                .shadow(lift(theme.is_dark))
                .children(rows.collect::<Vec<_>>())
                .on_mouse_down_out(move |_, window, cx| close(Picked::Opened(false), window, cx));
            deferred(list).with_priority(1)
        });
        div()
            .relative()
            .child(
                div()
                    .id(self.id)
                    .flex()
                    .items_center()
                    .h(px(36.))
                    .px(px(12.))
                    .rounded(px(8.))
                    .bg(ground)
                    .cursor_pointer()
                    .children(shown)
                    .child(div().text_size(px(11.)).text_color(theme.muted).child("⌄"))
                    // While it is open, the list closes itself on any click outside.
                    .when(!is_open, |it| {
                        it.on_click(move |_, window, cx| on_pick(Picked::Opened(true), window, cx))
                    }),
            )
            .children(list)
    }
}
