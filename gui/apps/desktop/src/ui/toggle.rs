//! On or off, with what it means beside it.

use gpui::{App, IntoElement, RenderOnce, SharedString, Window, div, prelude::*, px};

use super::theme::ActiveTheme as _;
use super::words::words;

type OnChange = Box<dyn Fn(bool, &mut Window, &mut App)>;

#[derive(IntoElement)]
pub struct Toggle {
    id: &'static str,
    label: SharedString,
    is_on: bool,
    on_change: OnChange,
}

#[must_use]
pub fn toggle(
    id: &'static str,
    label: impl Into<SharedString>,
    is_on: bool,
    on_change: impl Fn(bool, &mut Window, &mut App) + 'static,
) -> Toggle {
    Toggle {
        id,
        label: label.into(),
        is_on,
        on_change: Box::new(on_change),
    }
}

impl RenderOnce for Toggle {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let (is_on, on_change) = (self.is_on, self.on_change);
        let knob = if is_on { theme.panel } else { theme.muted };
        let ground = if is_on { theme.ink } else { theme.card_hover };
        div()
            .id(self.id)
            .role(gpui::Role::Switch)
            .aria_label(self.label.clone())
            .flex()
            .flex_none()
            .items_center()
            .gap(px(10.))
            .cursor_pointer()
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .w(px(30.))
                    .h(px(17.))
                    .px(px(2.5))
                    .rounded(px(8.5))
                    .bg(ground)
                    .when(is_on, |it| it.justify_end())
                    .child(div().size(px(12.)).rounded(px(6.)).bg(knob)),
            )
            .child(words(self.label, 13., theme.body))
            .on_click(move |_, window, cx| on_change(!is_on, window, cx))
    }
}
