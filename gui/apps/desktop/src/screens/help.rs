//! The words, the marks, and the keys.

use std::slice;

use gpui::{
    App, AppContext as _, Context, FocusHandle, Focusable, Render, Window, div, prelude::*, px,
};
use nook_app_model::card::{Mark, Tone};
use nook_words::say;

use crate::keys::{Keys, help};
use crate::settings::in_use;
use crate::shell;
use crate::ui::mark::sign;
use crate::ui::sheet::{Dialog, key_cap};
use crate::ui::theme::ActiveTheme as _;
use crate::ui::words::{strong, words};

fn columns() -> [(&'static str, &'static str); 4] {
    [
        (say!("Queued"), say!("Waits for a slot or other tasks.")),
        (say!("Working"), say!("An agent or a gate runs.")),
        (
            say!("Needs you"),
            say!("Waits for you to decide or answer."),
        ),
        (say!("Ready"), say!("Passed. Its pull request is left.")),
    ]
}

fn marks() -> [(Mark, Tone, &'static str); 7] {
    [
        (Mark::Turns, Tone::Works, say!("It works.")),
        (Mark::Good, Tone::Done, say!("Done, and nothing was wrong.")),
        (Mark::Asks, Tone::Waits, say!("It waits for you.")),
        (Mark::Bad, Tone::Stopped, say!("It did not pass.")),
        (Mark::Broken, Tone::Stopped, say!("It could not go on.")),
        (Mark::Open, Tone::Quiet, say!("It comes later.")),
        (Mark::Without, Tone::Quiet, say!("Nobody had to.")),
    ]
}

pub fn open(window: &mut Window, cx: &mut App) {
    let view = cx.new(|cx| Help(cx.focus_handle()));
    shell::open(view, window, cx);
}

struct Help(FocusHandle);

impl Focusable for Help {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.0.clone()
    }
}

impl Render for Help {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let part = |title: &'static str| {
            div()
                .flex()
                .flex_col()
                .gap(px(5.))
                .pb(px(14.))
                .child(strong(title, 13.5, theme.ink).pb(px(2.)))
        };
        let row = || div().flex().items_center().gap(px(12.));
        let words_and_marks = div()
            .flex_1()
            .min_w_0()
            .child(
                part(say!("The columns")).children(columns().map(|(name, means)| {
                    row()
                        .child(words(name, 13., theme.ink).flex_none().w(px(84.)))
                        .child(words(means, 13., theme.muted))
                })),
            )
            .child(
                part(say!("The marks")).children(marks().map(|(mark, tone, means)| {
                    row()
                        .child(div().flex_none().w(px(24.)).child(sign(
                            mark,
                            theme.of_tone(tone),
                            px(13.),
                        )))
                        .child(words(means, 13., theme.muted))
                })),
            );
        let help = help(in_use(cx).keys());
        let keys = |parts: &[Keys]| {
            let parts = parts.iter().map(|keys| {
                part(keys.about).children(keys.rows.iter().map(|(key, does)| {
                    row()
                        .child(key_cap(key.clone(), theme.ink).flex_none().w(px(126.)))
                        .child(words(*does, 13., theme.muted))
                }))
            });
            parts.collect::<Vec<_>>()
        };
        let [go, to_project, decide, in_task, open] =
            help.each_ref().map(slice::from_ref).map(keys);
        let column = || div().flex_1().min_w_0();
        let mut dialog = Dialog::new(say!("Help"))
            .about(say!("Words, marks, and keys"))
            .child(
                div()
                    .flex()
                    .gap(px(28.))
                    .child(words_and_marks.children(open))
                    .child(column().children(go).children(to_project))
                    .child(column().children(decide).children(in_task)),
            );
        dialog.width = 1040.;
        dialog.has_cross = true;
        div().track_focus(&self.0).child(dialog.build(cx))
    }
}
