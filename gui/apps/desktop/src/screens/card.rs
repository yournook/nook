//! The card of a task: what it is, how it stands and since when, and its stages.

use gpui::{
    App, FontWeight, Hsla, IntoElement, RenderOnce, SharedString, Window, div, prelude::*, px,
};
use nook_app_model::card::{Card, Stage, Tone};

use crate::ui::fonts;
use crate::ui::mark::sign;
use crate::ui::theme::ActiveTheme as _;
use crate::ui::words::{line, medium, mono, strong};

#[derive(IntoElement)]
pub struct CardFace {
    pub card: Card,
    /// The project, where several are on the board.
    pub project: Option<SharedString>,
}

/// The cause, and how many more there are, which is still shown if the cause has no room.
fn split(reason: &str) -> (&str, Option<&str>) {
    match reason.rsplit_once(" +") {
        Some((cause, more)) if more.bytes().all(|byte| byte.is_ascii_digit()) => {
            (cause, Some(&reason[cause.len() + 1..]))
        }
        _ => (reason, None),
    }
}

/// The sentence of a state. Yellow is the mark and the count, because a line of dark yellow reads
/// as brown.
#[must_use]
pub fn color_of_reason(tone: Tone, cx: &App) -> Hsla {
    let theme = cx.theme();
    match tone {
        Tone::Stopped => theme.red,
        Tone::Waits => theme.body,
        _ => theme.muted,
    }
}

/// `✓Agent ▸Gates ·You ·PR`.
pub fn stages(
    stages: &[Stage],
    pull_request: Option<u64>,
    size: f32,
    cx: &App,
) -> impl IntoElement + use<> {
    let theme = cx.theme().clone();
    let stages: Vec<_> = { stages.iter() }
        .map(|stage| {
            let color = theme.of_tone(stage.tone);
            let name = match pull_request {
                Some(number) if stage.name == "PR" => format!("PR #{number}").into(),
                _ => SharedString::from(stage.name),
            };
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(size * 0.1))
                .child(sign(stage.mark, color, px(size)))
                .child(mono(name, size, color).font(fonts::mono(FontWeight::MEDIUM)))
        })
        .collect();
    div()
        .flex()
        .flex_none()
        .gap(px(size * 0.78))
        .children(stages)
}

impl RenderOnce for CardFace {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme().clone();
        let card = self.card;
        let (cause, more) = split(&card.reason);
        let color = color_of_reason(card.tone, cx);
        let title = if card.needs_you {
            strong(card.title, 14., theme.ink)
        } else {
            medium(card.title, 14., theme.ink)
        };
        div()
            .flex()
            .flex_col()
            .gap(px(4.))
            .min_w_0()
            .child(title.line_clamp(3).text_ellipsis().mb(px(2.)))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .h(px(18.))
                    .child(sign(card.mark, theme.of_tone(card.tone), px(11.5)))
                    .child(
                        mono(card.task.to_string(), 11.5, theme.body)
                            .flex_none()
                            .font(fonts::mono(FontWeight::MEDIUM)),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_1()
                            .min_w_0()
                            .gap(px(7.))
                            .items_center()
                            .child(line(cause.to_owned(), 12.5, color))
                            .children(more.map(|more| {
                                mono(more.to_owned(), 11.5, color)
                                    .flex_none()
                                    .font(fonts::mono(FontWeight::BOLD))
                            })),
                    )
                    .children(self.project.map(|project| {
                        line(project, 12.5, theme.muted).flex_none().max_w(px(140.))
                    }))
                    .child(line(card.age, 12.5, theme.muted).flex_none()),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .justify_between()
                    .gap_x(px(10.))
                    .mt(px(3.))
                    .child(stages(&card.stages, card.pull_request, 10.5, cx))
                    .children(card.issue.map(|issue| {
                        mono(format!("Issue #{issue}"), 10.5, theme.body).flex_none()
                    })),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::split;

    #[test]
    fn only_a_number_at_the_end_is_apart_from_the_cause() {
        assert_eq!(
            split("Specs are approved by humans +3"),
            ("Specs are approved by humans", Some("+3"))
        );
        assert_eq!(split("Add a +b flag"), ("Add a +b flag", None));
        assert_eq!(split("Every check passed"), ("Every check passed", None));
    }
}
