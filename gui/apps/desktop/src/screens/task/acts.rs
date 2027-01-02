//! What can be done about the task, in the same place in both views. The button that stands out is
//! always the last one, in the corner.

use gpui::{Context, Div, IntoElement, div, prelude::*, px};
use nook_app_model::action::{Do, Step};
use nook_app_model::notes::LineNote;
use nook_app_model::review::Lead;
use nook_words::say;

use super::{TaskWindow, decide, evidence::Shown, next_task_switch};
use crate::nook::Nook;
use crate::ui::button::{Button, button};
use crate::ui::theme::ActiveTheme as _;
use crate::ui::words::{line, mono, strong, told, words};

/// Above a text that the person began when they saw another run.
fn of_earlier_run() -> &'static str {
    say!("Written about an earlier run.")
}

impl TaskWindow {
    fn button_of(&self, step: &Step, is_lead: bool, cx: &mut Context<Self>) -> Option<Button> {
        let by = step.by?;
        let id = gpui::ElementId::Name(format!("{by:?}").into());
        Some(
            button(id, step.name.clone())
                .main(is_lead)
                .disabled(self.is_rejected(cx))
                .on_click(cx.listener(move |view, _, window, cx| view.act(by, window, cx))),
        )
    }

    pub(super) fn acts(&self, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme().clone();
        let empty = div().flex_none();
        let Some(read) = &self.read else {
            return empty;
        };
        let review = &read.review;
        let Some(task) = self.task(cx).cloned() else {
            return empty;
        };
        let (left, lead) = (review.left(&task), review.lead(self.thing, &task));
        let is_lead = |by: Option<Do>| matches!(lead, Some(Lead::Do(step)) if step.by == by);
        // What takes the task on and the rejection are buttons, and the rest are words below.
        let is_large =
            |step: &&Step| !step.is_small && (step.goes_on || step.by == Some(Do::Reject));
        let has_notes = matches!(lead, Some(Lead::Reject { .. }));
        let large = { review.steps.iter().rev() }.filter(is_large);
        let large = large.filter(|step| !(has_notes && step.by == Some(Do::Reject)));
        let mut large: Vec<&Step> = large.collect();
        large.sort_by_key(|step| is_lead(step.by));
        let mut buttons: Vec<Button> = { large.iter() }
            .filter_map(|step| self.button_of(step, is_lead(step.by), cx))
            .collect();
        match &lead {
            Some(next @ Lead::Next { thing }) => {
                let thing = *thing;
                let next = button("next", next.name())
                    .after(Some(say!("{number} left", number = left)))
                    .main(true)
                    .on_click(cx.listener(move |view, _, window, cx| {
                        view.show_thing(thing, window, cx);
                    }));
                buttons.push(next);
            }
            Some(reject @ Lead::Reject { .. }) => {
                let name = reject.name();
                buttons.push(
                    button("reject-notes", name)
                        .main(true)
                        .disabled(self.is_rejected(cx))
                        .on_click(cx.listener(|view, _, window, cx| view.reject(window, cx))),
                );
            }
            Some(Lead::Do(_)) | None => {}
        }
        let small = review.steps.iter().filter(|step| !is_large(step));
        let (sentences, small): (Vec<&Step>, Vec<&Step>) =
            small.partition(|step| step.by.is_none());
        let small: Vec<Button> = { small.into_iter() }
            .filter_map(|step| Some(self.button_of(step, false, cx)?.quiet()))
            .collect();
        let github = self.github(cx);
        let can_reject = review.has(Do::Reject);
        let says = { sentences.first() }
            .map(|step| step.does.clone())
            .or_else(|| large.last().map(|step| step.does.clone()));
        let left_side = if can_reject {
            let field = div()
                .flex_1()
                .min_w_0()
                .px(px(13.))
                .py(px(7.))
                .rounded(px(8.))
                .bg(if theme.is_dark {
                    theme.card_hover
                } else {
                    theme.card
                })
                .flex()
                .items_end()
                .gap(px(8.))
                .child(div().flex_1().min_w_0().child(self.field.clone()))
                .child(self.send_arrow(cx));
            field.into_any_element()
        } else {
            line(says.unwrap_or_default(), 12.5, theme.muted)
                .flex_1()
                .into_any_element()
        };
        let notes = task.open_notes();
        let notes = (can_reject && !notes.is_empty()).then(|| Self::notes_row(&notes, cx));
        let is_old = can_reject && {
            let of = self.attempt();
            of.is_some_and(|now| Nook::read(cx).is_draft_old(&self.key, &now))
        };
        let old = is_old.then(|| words(of_earlier_run(), 12.5, theme.yellow).pb(px(6.)));
        empty
            .pt(px(8.))
            .pb(px(12.))
            .children(notes)
            .children(old)
            .child(
                div()
                    .flex()
                    .items_end()
                    .gap(px(8.))
                    .min_h(px(34.))
                    .child(left_side)
                    .children(buttons),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_x(px(30.))
                    .min_h(px(30.))
                    .pt(px(6.))
                    .children(small)
                    .children(github)
                    .child(div().flex_1())
                    .children(can_reject.then(|| next_task_switch(cx))),
            )
    }

    /// Sends what was written back to the agent.
    fn send_arrow(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let has_text = !self.field.read(cx).text().trim().is_empty();
        div()
            .id("send")
            .role(gpui::Role::Button)
            .aria_label(say!("Reject with this"))
            .flex_none()
            .text_size(px(14.))
            .text_color(if has_text { theme.ink } else { theme.muted })
            .cursor_pointer()
            .child("→")
            .on_click(cx.listener(|view, _, window, cx| view.act(Do::Reject, window, cx)))
    }

    /// Beside everything that is known, each button says what it does.
    pub(super) fn acts_with_captions(&self, cx: &mut Context<Self>) -> Div {
        let theme = cx.theme().clone();
        let Some(read) = &self.read else {
            return div();
        };
        let review = &read.review;
        let Some(task) = self.task(cx) else {
            return div();
        };
        let left = review.left(task);
        let lead = match review.lead(self.thing, task) {
            Some(Lead::Do(step)) => step.by,
            Some(Lead::Reject { .. }) => Some(Do::Reject),
            Some(Lead::Next { .. }) | None => None,
        };
        let is_large = |step: &&Step| !step.is_small && step.by.is_some();
        let goes_on = |step: &Step| step.goes_on || step.by == Some(Do::Reject);
        let (mut main, others): (Vec<&Step>, Vec<&Step>) = review
            .steps
            .iter()
            .filter(is_large)
            .partition(|step| goes_on(step));
        main.sort_by_key(|step| step.goes_on);
        let main = main.into_iter().filter_map(|step| {
            let button = self.button_of(step, lead == step.by, cx)?;
            let caption = if step.by == Some(Do::Approve) && left > 0 {
                strong(say!("{left} not looked at yet", left), 12.5, theme.yellow)
            } else {
                told(&step.does, 12.5, theme.muted)
                    .max_w(px(280.))
                    .text_right()
            };
            Some(
                div()
                    .flex()
                    .flex_col()
                    .items_end()
                    .gap(px(6.))
                    .child(button)
                    .child(caption),
            )
        });
        let main: Vec<_> = main.collect();
        let others = others
            .into_iter()
            .filter_map(|step| self.button_of(step, false, cx));
        let others: Vec<_> = others.collect();
        let small = review.steps.iter().filter(|step| step.is_small);
        let small = small.filter_map(|step| Some(self.button_of(step, false, cx)?.quiet()));
        let small: Vec<_> = small.collect();
        div()
            .flex()
            .flex_col()
            .flex_none()
            .pt(px(16.))
            .pb(px(8.))
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(10.))
                    .min_h(px(60.))
                    .children(others)
                    .child(div().w(px(24.)))
                    .children(main),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_x(px(24.))
                    .min_h(px(30.))
                    .child(
                        button("leave", say!("Close"))
                            .quiet()
                            .on_click(|_, window, cx| crate::shell::close(window, cx)),
                    )
                    .children(small)
                    .children(self.github(cx)),
            )
    }

    fn github(&self, _: &Context<Self>) -> Option<Button> {
        let read = self.read.as_ref()?;
        let key = self.key.clone();
        (read.review.page.is_some() || read.task.issue.is_some()).then(|| {
            button("github", "GitHub")
                .quiet()
                .on_click(move |_, window, cx| {
                    decide::open_on_github(&key, window, cx);
                })
        })
    }

    /// The notes that go along with a rejection, each of which leads to its line.
    fn notes_row(notes: &[&LineNote], cx: &mut Context<Self>) -> Div {
        let theme = cx.theme().clone();
        let rows = notes.iter().take(3).enumerate().map(|(at, note)| {
            let place = Shown::File {
                path: note.place.path.clone(),
                line: Some(note.place.line),
            };
            let number = note.number;
            let name = nook_app_model::clean::one_line(&note.place.path);
            let color = if note.is_gone {
                theme.muted
            } else {
                theme.yellow
            };
            div()
                .id(("note", at))
                .flex()
                .items_center()
                .gap(px(10.))
                .min_h(px(24.))
                .cursor_pointer()
                .child(mono(format!("{name}:{}", note.place.line), 11.5, color).flex_none())
                .child(
                    line(
                        nook_app_model::clean::one_line(&note.text),
                        12.5,
                        theme.body,
                    )
                    .flex_1(),
                )
                .child(Self::settle_button(number, true, cx))
                .on_click(cx.listener(move |view, _, window, cx| {
                    let place = place.clone();
                    view.viewer
                        .update(cx, |viewer, cx| viewer.show(place, window, cx));
                }))
        });
        let rows: Vec<_> = rows.collect();
        let more = notes.len().saturating_sub(3);
        div()
            .flex()
            .flex_col()
            .pb(px(6.))
            .children(rows)
            .when(more > 0, |it| {
                it.child(words(
                    say!("and {count} more", count = more),
                    12.,
                    theme.muted,
                ))
            })
    }

    /// Settles the note with the `number`, or opens it again.
    pub(super) fn settle_button(number: u64, settles: bool, cx: &mut Context<Self>) -> Button {
        let name = if settles {
            say!("Settled", as "a button at a note on a line")
        } else {
            say!("Open again", as "a button at a note on a line")
        };
        button(("settle", number), name)
            .height(px(22.))
            .quiet()
            .on_click(cx.listener(move |view, _, _, cx| {
                cx.stop_propagation();
                Nook::of(cx).update(cx, |nook, cx| {
                    nook.settle_note(&view.key, number, settles, cx);
                });
            }))
    }
}
