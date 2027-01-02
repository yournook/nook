//! How much of the plans of the agents is used.

use gpui::{
    App, AppContext as _, Context, Div, FocusHandle, Focusable, FontWeight, Render, Stateful,
    Window, div, prelude::*, px, relative,
};
use nook_app_model::usage::{Share, short, whole};
use nook_words::say;

use crate::nook::{Nook, ask, said};
use crate::shell::{self, warn};
use crate::ui::button::button;
use crate::ui::fonts;
use crate::ui::sheet::Dialog;
use crate::ui::theme::ActiveTheme as _;
use crate::ui::words::{mono, strong, words};

/// The last row of the sidebar, such as `claude 5% 3h41m 49% 1d8h`.
#[must_use]
pub fn row(cx: &App) -> Stateful<Div> {
    let theme = cx.theme().clone();
    let nook = Nook::read(cx);
    let now = nook.now().at;
    let usages = nook
        .snapshot()
        .usage
        .iter()
        .flat_map(|usage| usage.usages.iter());
    let agents = usages.filter_map(|usage| short(usage, now)).map(|agent| {
        let shares = agent.shares.into_iter().map(|share| {
            let color = if share.is_near {
                theme.yellow
            } else {
                theme.body
            };
            div()
                .flex()
                .gap(px(5.))
                .child(mono(format!("{}%", share.percent), 11., color))
                .children(share.left.map(|left| mono(left, 11., theme.muted)))
        });
        div()
            .flex()
            .gap(px(12.))
            .child(mono(agent.name, 11., theme.muted))
            .children(shares.collect::<Vec<_>>())
    });
    let agents: Vec<_> = agents.collect();
    div()
        .id("usage")
        .flex()
        .flex_col()
        .flex_none()
        .gap(px(4.))
        .px(px(12.))
        .pt(px(12.))
        .pb(px(8.))
        .when(!agents.is_empty(), |it| {
            it.cursor_pointer()
                .on_click(|_, window, cx| open(window, cx))
        })
        .children(agents)
}

pub fn open(window: &mut Window, cx: &mut App) {
    let view = cx.new(|cx| UsageDialog(cx.focus_handle()));
    shell::open(view, window, cx);
}

pub(crate) struct UsageDialog(FocusHandle);

impl UsageDialog {
    fn share(share: &Share, cx: &App) -> Div {
        let theme = cx.theme();
        let color = if share.is_near {
            theme.yellow_line
        } else {
            theme.ink
        };
        #[expect(clippy::cast_precision_loss, reason = "a length on the screen")]
        let part = (share.percent.min(100) as f32) / 100.;
        let left = share
            .left
            .as_ref()
            .map(|left| say!("starts again in {left}", left));
        div()
            .flex()
            .items_center()
            .gap(px(12.))
            .child(
                words(share.name.clone(), 13., theme.body)
                    .flex_none()
                    .w(px(110.)),
            )
            .child(
                div()
                    .flex_1()
                    .h(px(6.))
                    .rounded(px(3.))
                    .bg(theme.card_hover)
                    .child(div().h_full().w(relative(part)).rounded(px(3.)).bg(color)),
            )
            .child(
                mono(format!("{}%", share.percent), 12., theme.ink)
                    .font(fonts::mono(FontWeight::BOLD))
                    .flex_none()
                    .w(px(40.)),
            )
            .child(
                words(left.unwrap_or_default(), 12.5, theme.muted)
                    .flex_none()
                    .w(px(160.)),
            )
    }
}

impl Focusable for UsageDialog {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.0.clone()
    }
}

impl Render for UsageDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let nook = Nook::read(cx);
        let now = nook.now().at;
        let usages = nook
            .snapshot()
            .usage
            .iter()
            .flat_map(|usage| usage.usages.iter());
        let agents: Vec<_> = usages.filter_map(|usage| whole(usage, now)).collect();
        let is_empty = agents.is_empty();
        let agents = agents.into_iter().map(|agent| {
            let shares = agent.shares.iter().map(|share| Self::share(share, cx));
            div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .pb(px(10.))
                .child(strong(agent.name, 14., theme.ink))
                .children(shares.collect::<Vec<_>>())
                .children(agent.says.map(|says| words(says, 13., theme.muted)))
        });
        let mut dialog = Dialog::new(say!("Usage")).children(agents.collect::<Vec<_>>());
        if is_empty {
            dialog = dialog.child(words(
                say!("No agent with a plan is set up in your projects."),
                14.,
                theme.muted,
            ));
        } else {
            let again =
                button("again", say!("Ask again")).on_click(cx.listener(|_, _, window, cx| {
                    ask(
                        nook_app_model::Machine::refresh_usage,
                        |_: &mut Self, answer, window, cx| {
                            if let Err(failure) = answer {
                                warn(said(&failure), window, cx);
                            }
                        },
                        window,
                        cx,
                    );
                }));
            dialog.left = Some(again.into_any_element());
        }
        dialog.has_cross = true;
        div().track_focus(&self.0).child(dialog.build(cx))
    }
}
