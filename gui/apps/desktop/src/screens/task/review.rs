//! One reason at a time, large, with what shows it.

use gpui::{Context, Div, FontWeight, SharedString, Stateful, div, prelude::*, px};
use nook_app_model::card::{Tone, standing};
use nook_app_model::review::{Evidence, Reason};
use nook_words::say;

use super::TaskWindow;
use super::evidence::Shown;
use crate::nook::Nook;
use crate::ui::fonts;
use crate::ui::mark::dot;
use crate::ui::theme::ActiveTheme as _;
use crate::ui::words::{line, medium, mono, strong, words};

/// A path or a name from code, in the font for that.
pub(in crate::screens) fn is_path(text: &str) -> bool {
    !text.contains(char::is_whitespace) && text.contains(['/', '.'])
}

pub(super) fn last_part(path: &str) -> &str {
    path.rsplit('/')
        .find(|part| !part.is_empty())
        .unwrap_or(path)
}

impl TaskWindow {
    /// The reasons as a list to go through. With only one, there is no list.
    fn rail(&self, cx: &mut Context<Self>) -> Option<Div> {
        let theme = cx.theme().clone();
        let read = self.read.as_ref()?;
        let review = &read.review;
        if review.reasons.len() < 2 {
            return None;
        }
        let nook = Nook::read(cx);
        let is_seen: Vec<bool> = { review.reasons.iter() }
            .map(|reason| nook.has_seen(&self.key, review, reason))
            .collect();
        let seen = is_seen.iter().filter(|seen| **seen).count();
        let rows = review.reasons.iter().zip(is_seen).enumerate();
        let rows = rows.map(|(at, (reason, is_seen))| self.reason_row(at, reason, is_seen, cx));
        Some(
            div()
                .flex()
                .flex_col()
                .flex_none()
                .w(px(236.))
                .p(px(10.))
                .pt(px(16.))
                // A sheet does not cut off what is in its corners.
                .rounded_bl(px(14.))
                .bg(theme.rail)
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .justify_between()
                        .px(px(10.))
                        .pb(px(8.))
                        .child(words(say!("Look at"), 12.5, theme.muted))
                        .child(words(
                            say!("{seen} of {total}", seen, total = review.reasons.len()),
                            12.5,
                            theme.muted,
                        )),
                )
                .child(
                    div()
                        .id("reasons")
                        .track_scroll(&self.list)
                        .overflow_y_scroll()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_h_0()
                        .children(rows.collect::<Vec<_>>()),
                ),
        )
    }

    fn reason_row(
        &self,
        at: usize,
        reason: &Reason,
        is_seen: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let theme = cx.theme().clone();
        let is_shown = self.reason == Some(at);
        let about = reason.about.clone().or_else(|| reason.says.clone());
        let hovered = theme.pick.opacity(0.55);
        let color = if is_seen && !is_shown {
            theme.line
        } else {
            theme.yellow_line
        };
        div()
            .id(("reason", at))
            .role(gpui::Role::Button)
            .aria_label(SharedString::from(reason.title.clone()))
            .flex()
            .flex_none()
            .gap(px(10.))
            .px(px(10.))
            .py(px(7.))
            .rounded(px(8.))
            .cursor_pointer()
            .when(is_shown, |it| it.bg(theme.pick))
            .when(!is_shown, |it| it.hover(move |style| style.bg(hovered)))
            .child(div().pt(px(6.)).child(dot(color, is_shown || is_seen)))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .child(
                        medium(reason.title.clone(), 13., theme.ink)
                            .when(is_seen && !is_shown, |it| it.text_color(theme.muted)),
                    )
                    .children(about.map(|about| {
                        if is_path(&about) {
                            mono(last_part(&about).to_owned(), 11., theme.muted).truncate()
                        } else {
                            line(about, 12.5, theme.muted)
                        }
                    })),
            )
            .on_click(cx.listener(move |view, _, window, cx| view.show_reason(at, window, cx)))
    }

    pub(super) fn review(&self, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme().clone();
        let reason = self.reason.and_then(|at| self.reasons().get(at));
        let is_stop = { self.task(cx) }.is_some_and(|task| standing(task).1 == Tone::Stopped);
        let say = reason.map(|reason| {
            let color = if is_stop { theme.red } else { theme.ink };
            let about = reason.about.as_ref().map(|about| {
                let shown = if is_path(about) {
                    last_part(about)
                } else {
                    about
                };
                div()
                    .min_w_0()
                    .truncate()
                    .text_size(px(21.))
                    .line_height(px(30.))
                    .text_color(theme.ink)
                    .font(if is_path(about) {
                        fonts::mono(FontWeight::NORMAL)
                    } else {
                        fonts::sans(FontWeight::NORMAL)
                    })
                    .when(is_path(about), |it| it.text_size(px(18.)))
                    .child(SharedString::from(shown.to_owned()))
            });
            div()
                .flex()
                .flex_col()
                .flex_none()
                .gap(px(2.))
                .pb(px(14.))
                .child(
                    div()
                        .flex()
                        .items_baseline()
                        .gap(px(8.))
                        .min_w_0()
                        .child(
                            strong(reason.title.clone(), 21., color)
                                .font(fonts::sans(FontWeight::BOLD))
                                .max_h(px(62.))
                                .overflow_hidden(),
                        )
                        .children(about),
                )
                .children(
                    reason
                        .says
                        .clone()
                        .map(|says| words(says, 14.5, theme.body).line_clamp(3)),
                )
        });
        // The reason stands over it in large letters.
        self.viewer
            .update(cx, |viewer, _| viewer.surround(None, None));
        let others = self.others(reason, cx);
        let main = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .px(px(24.))
            .pt(px(20.))
            .children(say)
            .child(div().flex_1().min_h_0().child(self.viewer.clone()))
            .child(others)
            .child(self.acts(cx));
        div()
            .flex()
            .flex_1()
            .min_h_0()
            .children(self.rail(cx))
            .child(main)
    }

    /// What else shows the reason, and what was asked, each in one line.
    fn others(&self, reason: Option<&Reason>, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme().clone();
        let shown = self.viewer.read(cx).shown().cloned();
        let evidence = reason
            .into_iter()
            .flat_map(|reason| &reason.evidence)
            .map(|evidence| {
                let name = match evidence {
                    Evidence::File { .. } => say!("Code"),
                    Evidence::Changes => say!("Changes"),
                    Evidence::Log { .. } => say!("Log"),
                    Evidence::Text { .. } => say!("What was said"),
                    Evidence::Page { .. } => say!("On GitHub"),
                };
                (name, evidence.title(), Shown::from(evidence))
            });
        let asked = self
            .read
            .as_ref()
            .and_then(|read| read.details.asked.first());
        let asked = asked.map(|asked| {
            let text = nook_app_model::clean::everything(&asked.text);
            let first = nook_app_model::clean::one_line(text.lines().next().unwrap_or_default());
            let title = say!("What was asked").to_owned();
            (say!("What was asked"), first, Shown::Text { title, text })
        });
        let all: Vec<_> = evidence.chain(asked).collect();
        let rows = all
            .into_iter()
            .filter(|(.., place)| shown.as_ref() != Some(place));
        let rows = rows.take(4).enumerate().map(|(at, (name, says, place))| {
            let hovered = theme.card_hover;
            div()
                .id(("other", at))
                .flex()
                .items_center()
                .h(px(26.))
                .mx(px(-8.))
                .px(px(8.))
                .rounded(px(6.))
                .cursor_pointer()
                .hover(move |style| style.bg(hovered))
                .child(words(name, 12.5, theme.muted).flex_none().w(px(130.)))
                .child(mono(says, 11.5, theme.body).truncate())
                .on_click(cx.listener(move |view, _, window, cx| {
                    let place = place.clone();
                    view.viewer
                        .update(cx, |viewer, cx| viewer.show(place, window, cx));
                    cx.notify();
                }))
        });
        div()
            .flex()
            .flex_col()
            .flex_none()
            .pt(px(8.))
            .children(rows.collect::<Vec<_>>())
    }
}
