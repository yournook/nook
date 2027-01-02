//! A newer version of nook: what is new in it, and the update.

use gpui::{
    AnyElement, App, AppContext as _, Context, Div, FocusHandle, Focusable, FontWeight,
    IntoElement, Render, Subscription, Window, div, prelude::*, px,
};
use nook_app_model::card::Mark;
use nook_app_model::nook_client::update::{
    Choice, Newer, NoteLine, Part, Progress, Stage, note_lines,
};
use nook_words::say;

use super::sending::Drawn;
use crate::keys;
use crate::shell::{self, close};
use crate::ui::button::{Button, button};
use crate::ui::fonts;
use crate::ui::mark::sign;
use crate::ui::sheet::{Dialog, label, well};
use crate::ui::theme::{ActiveTheme as _, Theme};
use crate::ui::words::{told, words};
use crate::updates::Updates;

/// Says what is known, and looks for a newer version if none is.
pub fn open(window: &mut Window, cx: &mut App) {
    show(Updates::open, window, cx);
}

/// As [`open`], and begins the update at once. It also brings this app to the version of the daemon,
/// or the daemon to that of this app.
pub fn update(window: &mut Window, cx: &mut App) {
    show(Updates::update, window, cx);
}

fn show(begin: fn(&mut Updates, &mut Context<Updates>), window: &mut Window, cx: &mut App) {
    shell::with(window, cx, move |shell, window, cx| {
        if shell.front::<NewVersion>().is_none() {
            let view = cx.new(NewVersion::new);
            shell::open(view, window, cx);
        }
        Updates::of(cx).update(cx, begin);
    });
}

pub(crate) struct NewVersion {
    focus: FocusHandle,
    /// These buttons.
    drawn: (Vec<Choice>, Drawn),
    _follows: [Subscription; 2],
}

impl NewVersion {
    fn new(cx: &mut Context<Self>) -> Self {
        let updates = Updates::of(cx);
        Self {
            focus: cx.focus_handle(),
            drawn: Default::default(),
            _follows: [
                cx.observe(&updates, |_, _, cx| cx.notify()),
                cx.on_release(move |_, cx| updates.update(cx, Updates::close)),
            ],
        }
    }
}

fn choose(choice: Choice, window: &mut Window, cx: &mut App) {
    let is_open = Updates::of(cx).update(cx, |updates, cx| {
        updates.choose(choice, cx);
        updates.is_open()
    });
    if choice == Choice::Close || !is_open {
        close(window, cx);
    }
}

/// What goes on, and not away.
fn is_main(choice: Choice) -> bool {
    match choice {
        Choice::Update | Choice::StartAgain | Choice::TryAgain => true,
        Choice::Later | Choice::Close => false,
    }
}

fn button_of(choice: Choice) -> Button {
    let id = match choice {
        Choice::Update => "update",
        Choice::Later => "later",
        Choice::StartAgain => "start-again",
        Choice::TryAgain => "try-again",
        Choice::Close => "close-it",
    };
    button(id, choice.text())
        .main(is_main(choice))
        .on_click(move |_, window, cx| choose(choice, window, cx))
}

fn part(part: Part, now: Part, theme: &Theme) -> Div {
    let (mark, color, ink) = match part.progress(now) {
        Progress::Done => (Mark::Good, theme.green, theme.body),
        Progress::Runs => (Mark::Turns, theme.blue, theme.ink),
        Progress::Comes => (Mark::Open, theme.dim, theme.muted),
    };
    div()
        .flex()
        .items_center()
        .gap(px(10.))
        .child(sign(mark, color, px(13.)))
        .child(words(part.text(), 14., ink))
}

/// Plain text, because it comes from a page.
fn notes(newer: &Newer, cx: &App) -> Vec<AnyElement> {
    let (theme, version) = (cx.theme(), newer.version);
    let Some(notes) = &newer.notes else {
        let says = say!("The page of nook {version} says what is new.", version);
        return vec![words(says, 13.5, theme.muted).into_any_element()];
    };
    let lines = note_lines(notes).into_iter().map(|line| match line {
        NoteLine::Heading(text) => {
            told(&text, 13.5, theme.ink).font(fonts::sans(FontWeight::SEMIBOLD))
        }
        NoteLine::Point(text) => div()
            .flex()
            .gap(px(8.))
            .child(words("•", 13.5, theme.muted).flex_none())
            .child(told(&text, 13.5, theme.body).flex_1()),
        // An empty one keeps its height.
        NoteLine::Plain(text) if text.is_empty() => words(" ", 13.5, theme.body),
        NoteLine::Plain(text) => told(&text, 13.5, theme.body),
    });
    let lines = div().flex().flex_col().children(lines);
    vec![
        label(say!("What is new in nook {version}:", version), cx).into_any_element(),
        well(lines, cx).into_any_element(),
    ]
}

impl Focusable for NewVersion {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for NewVersion {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let updates = Updates::of(cx).read(cx);
        let (stage, choices) = (updates.stage().clone(), updates.choices(cx));
        let mut dialog = Dialog::new(say!("Update nook"));
        let color = match stage {
            Stage::CouldNotLook(_) | Stage::CouldNotUpdate(_) => theme.red,
            _ => theme.body,
        };
        // The red one is what is wrong.
        let colors = std::iter::once(color).chain(std::iter::repeat(theme.body));
        let sentences = updates.sentences(cx).into_iter().zip(colors);
        dialog = dialog.children(sentences.map(|(says, color)| told(&says, 14., color)));
        match &stage {
            Stage::Updating(now) => {
                dialog = dialog.children(Part::ALL.map(|it| part(it, *now, &theme)));
            }
            Stage::Offer(newer) => {
                dialog = dialog.children(notes(newer, cx));
                let page = button("page", say!("On GitHub")).quiet();
                let url = newer.version.page();
                dialog.left = Some(
                    page.on_click(move |_, _, cx| cx.open_url(&url))
                        .into_any_element(),
                );
            }
            _ => {}
        }
        if self.drawn.0 != choices {
            // An enter that was meant for the button before is not one for this.
            self.drawn = (choices.clone(), Drawn::default());
        }
        self.drawn.1.draw(cx);
        // The cross does that too.
        dialog.has_cross = choices.len() > 1;
        let buttons = choices.iter().copied().rev();
        let buttons = buttons.filter(|it| *it != Choice::Close || !dialog.has_cross);
        dialog.buttons = buttons.map(button_of).collect();
        let main = choices.into_iter().find(|it| is_main(*it));
        div()
            .track_focus(&self.focus)
            .key_context("Dialog")
            .on_action(cx.listener(move |view, _: &keys::Confirm, window, cx| {
                if let Some(main) = main.filter(|_| view.drawn.1.takes_enter(cx)) {
                    choose(main, window, cx);
                }
            }))
            .child(dialog.build(cx))
    }
}

#[cfg(test)]
mod tests;
