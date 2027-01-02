//! The end of the app.

use gpui::{
    App, AppContext as _, Context, FocusHandle, Focusable, Global, Render, Window, prelude::*,
};
use nook_words::say;

use crate::keys;
use crate::nook::Nook;
use crate::shell::{self, Shell, close};
use crate::ui::button::button;
use crate::ui::sheet::Dialog;
use crate::ui::theme::ActiveTheme as _;
use crate::ui::words::words;
use crate::{mac, window};

use super::sending::Drawn;

/// The app ends, also with what the person wrote.
struct Agreed;

impl Global for Agreed {}

/// Ends the app. If the person wrote something and did not send it, they are asked before.
pub fn quit(cx: &mut App) {
    if may_end(cx) {
        cx.quit();
    }
}

/// Ends the app without a question.
pub(crate) fn end(cx: &mut App) {
    cx.set_global(Agreed);
    cx.quit();
}

/// For every end, also one that no key and no menu of the app asks for.
pub fn ask_before_end(cx: &App) {
    let cx = cx.to_async();
    mac::ask_before_end(move || cx.update(may_end));
}

/// Also for an end that comes from outside, such as from the Dock or with that of the computer. If
/// it may not end yet, the person is asked.
pub fn may_end(cx: &mut App) -> bool {
    let may = cx.has_global::<Agreed>() || !would_lose_text(cx);
    if !may {
        ask(cx);
    }
    may
}

fn ask(cx: &mut App) {
    window::bring_to(
        |window, cx| {
            shell::with(window, cx, |shell, window, cx| {
                if shell.front::<Quit>().is_none() {
                    let view = cx.new(|cx| Quit {
                        focus: cx.focus_handle(),
                        drawn: Drawn::default(),
                    });
                    shell::open(view, window, cx);
                }
            });
        },
        cx,
    );
}

/// Nothing of it is in a file.
pub(crate) fn would_lose_text(cx: &App) -> bool {
    Nook::read(cx).unsent().is_some()
        || Shell::current(cx).is_some_and(|it| it.read(cx).has_text(cx))
}

struct Quit {
    focus: FocusHandle,
    drawn: Drawn,
}

impl Focusable for Quit {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Quit {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.drawn.draw(cx);
        let says = say!("You wrote something that is not sent. It is lost when nook quits.");
        let mut dialog = Dialog::new(say!("Quit nook?")).child(words(says, 14., cx.theme().muted));
        let stay = button("stay", say!("Keep open")).on_click(|_, window, cx| close(window, cx));
        let quit = button("quit", say!("Quit")).harsh(true);
        dialog.buttons = vec![stay, quit.on_click(|_, _, cx| end(cx))];
        gpui::div()
            .track_focus(&self.focus)
            .key_context("Dialog")
            .on_action(cx.listener(|view, _: &keys::Confirm, _, cx| {
                if view.drawn.takes_enter(cx) {
                    end(cx);
                }
            }))
            .child(dialog.build(cx))
    }
}

#[cfg(test)]
mod tests;
