//! What stands over the board: a window with a head, or a small dialog.

use gpui::{
    App, BoxShadow, Div, FontWeight, Hsla, IntoElement, SharedString, Stateful, div, hsla, point,
    prelude::*, px,
};
use nook_words::say;

use super::button::Button;
use super::fonts;
use super::theme::ActiveTheme as _;
use super::words::{line, mono, strong, told, words};

/// What lifts a list or a sheet from what is under it.
#[must_use]
pub fn lift(is_dark: bool) -> Vec<BoxShadow> {
    let shadow = |y: f32, blur: f32, opacity: f32| BoxShadow {
        color: hsla(0., 0., 0., opacity),
        offset: point(px(0.), px(y)),
        blur_radius: px(blur),
        spread_radius: px(0.),
        inset: false,
    };
    if is_dark {
        vec![shadow(24., 60., 0.6), shadow(2., 8., 0.4)]
    } else {
        vec![shadow(18., 48., 0.18), shadow(2., 6., 0.08)]
    }
}

/// An empty sheet. Its height is that of its content, and never more than that of the window.
#[must_use]
pub fn sheet(cx: &App) -> Div {
    let theme = cx.theme();
    div()
        .flex()
        .flex_col()
        .max_h_full()
        .max_w_full()
        // A click in it is not one outside of it.
        .occlude()
        .rounded(px(14.))
        .overflow_hidden()
        .bg(if theme.is_dark {
            theme.card
        } else {
            theme.panel
        })
        .shadow(lift(theme.is_dark))
}

/// The cross in the corner.
#[must_use]
pub fn cross(cx: &App) -> Stateful<Div> {
    let theme = cx.theme();
    let (ink, hovered) = (theme.ink, theme.card_hover);
    div()
        .id("close")
        .role(gpui::Role::Button)
        .aria_label(say!("Close"))
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(24.))
        .rounded(px(6.))
        .bg(if theme.is_dark {
            theme.card_hover
        } else {
            theme.card
        })
        .text_color(theme.muted)
        .text_size(px(13.))
        .cursor_pointer()
        .hover(move |style| style.bg(hovered).text_color(ink))
        .child("×")
        .on_click(|_, window, cx| crate::shell::close(window, cx))
}

/// A question to the person: what it is about, the question, and the buttons, of which the last one
/// goes on.
pub struct Dialog {
    pub title: SharedString,
    /// Such as `Task 18`.
    pub about: SharedString,
    pub body: Vec<gpui::AnyElement>,
    /// Why it did not work.
    pub problem: Option<SharedString>,
    /// Opposite the buttons.
    pub left: Option<gpui::AnyElement>,
    pub buttons: Vec<Button>,
    pub width: f32,
    /// For one without a button that leaves it.
    pub has_cross: bool,
}

impl Dialog {
    #[must_use]
    pub fn new(title: impl Into<SharedString>) -> Self {
        Self {
            title: title.into(),
            about: SharedString::default(),
            body: Vec::new(),
            problem: None,
            left: None,
            buttons: Vec::new(),
            width: 580.,
            has_cross: false,
        }
    }

    /// In quiet letters beside the title.
    #[must_use]
    pub fn about(mut self, about: impl Into<SharedString>) -> Self {
        self.about = about.into();
        self
    }

    #[must_use]
    pub fn child(mut self, element: impl IntoElement) -> Self {
        self.body.push(element.into_any_element());
        self
    }

    #[must_use]
    pub fn children(mut self, elements: impl IntoIterator<Item = impl IntoElement>) -> Self {
        self.body
            .extend(elements.into_iter().map(IntoElement::into_any_element));
        self
    }

    #[must_use]
    pub fn build(self, cx: &App) -> Div {
        let theme = cx.theme().clone();
        sheet(cx)
            .w(px(self.width))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(12.))
                    .pt(px(18.))
                    .pb(px(6.))
                    .px(px(26.))
                    .child(strong(self.title, 16., theme.ink).flex_none())
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(line(self.about, 12.5, theme.muted)),
                    )
                    .children(self.has_cross.then(|| cross(cx))),
            )
            .child(
                div()
                    .id("body")
                    .flex()
                    .flex_col()
                    .flex_initial()
                    .min_h_0()
                    .overflow_y_scroll()
                    .gap(px(12.))
                    .px(px(26.))
                    .py(px(8.))
                    .children(self.body),
            )
            // Above the buttons, also where the rest has to be scrolled.
            .children(self.problem.map(|problem| {
                div()
                    .flex_none()
                    .px(px(26.))
                    .pt(px(4.))
                    .child(told(&problem, 13., theme.red).line_clamp(6))
            }))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(10.))
                    .px(px(26.))
                    .pt(px(10.))
                    .pb(px(20.))
                    .children(self.left)
                    .child(div().flex_1())
                    .children(self.buttons),
            )
    }
}

/// The name of a part, over it.
#[must_use]
pub fn label(text: impl Into<SharedString>, cx: &App) -> Div {
    let theme = cx.theme();
    words(text, 12., theme.muted).font(fonts::sans(FontWeight::MEDIUM))
}

/// A field on its own ground.
#[must_use]
pub fn well(field: impl IntoElement, cx: &App) -> Div {
    let theme = cx.theme();
    let ground = if theme.is_dark {
        theme.card_hover
    } else {
        theme.card
    };
    div()
        .w_full()
        .min_w_0()
        .px(px(12.))
        .py(px(8.))
        .rounded(px(8.))
        .bg(ground)
        .child(field)
}

/// A key, such as in a menu.
#[must_use]
pub fn key_cap(key: impl Into<SharedString>, color: Hsla) -> Div {
    mono(key, 11.5, color)
}
