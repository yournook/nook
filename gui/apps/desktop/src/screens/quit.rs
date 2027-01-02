//! The end of the app.

use gpui::{App, AppContext as _, Context, FocusHandle, Focusable, Render, Window, prelude::*};
use nook_words::say;

use crate::keys;
use crate::nook::Nook;
use crate::shell::{self, Shell, close};
use crate::ui::button::button;
use crate::ui::sheet::Dialog;
use crate::ui::theme::ActiveTheme as _;
use crate::ui::words::words;
use crate::window;

use super::sending::Drawn;

/// Ends the app. If the person wrote something and did not send it, they are asked before.
pub fn quit(cx: &mut App) {
    if !would_lose_text(cx) {
        return cx.quit();
    }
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
    Nook::read(cx).has_unsent() || Shell::current(cx).is_some_and(|it| it.read(cx).has_text(cx))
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
        dialog.buttons = vec![stay, quit.on_click(|_, _, cx| cx.quit())];
        gpui::div()
            .track_focus(&self.focus)
            .key_context("Dialog")
            .on_action(cx.listener(|view, _: &keys::Confirm, _, cx| {
                if view.drawn.takes_enter(cx) {
                    cx.quit();
                }
            }))
            .child(dialog.build(cx))
    }
}

#[cfg(test)]
mod tests;
