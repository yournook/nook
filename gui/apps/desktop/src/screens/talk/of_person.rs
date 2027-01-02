//! The terminal of the person, in the window of a conversation. It closes with its shell.

use gpui::{AnyElement, App, Context, WeakEntity, Window, div, prelude::*, px};
use nook_app_model::clean::one_line;
use nook_app_model::nook_protocol::open_terminal::TerminalOf;
use nook_app_model::{TaskKey, TerminalKey};
use nook_words::say;

use super::{Phase, Talk, Whom};
use crate::nook::{Nook, order};
use crate::shell::{close_then, say, warn};
use crate::told::Told;
use crate::ui::button::button;
use crate::ui::theme::ActiveTheme as _;
use crate::ui::words::words;

pub(super) fn name_of(key: &TerminalKey, cx: &App) -> String {
    let snapshot = Nook::read(cx).snapshot();
    let label = { snapshot.project(&key.of.project) }.map(|project| one_line(&project.label));
    label.unwrap_or_else(|| key.of.project.to_string())
}

/// In its worktree, or says why there is none.
pub fn open_of_task(key: &TaskKey, window: &mut Window, cx: &mut App) {
    let snapshot = Nook::read(cx).snapshot().clone();
    let Some(task) = snapshot.task(key) else {
        return;
    };
    match task.why_no_terminal() {
        Some(why) => warn(why, window, cx),
        None => super::open_terminal(key.terminal(), window, cx),
    }
}

impl Talk {
    /// The shell has ended, or never started.
    pub(super) fn leave_closed(
        &self,
        of: &TerminalOf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let gone = self.gone.as_ref().map(ToString::to_string);
        let says = gone.unwrap_or_else(|| of.has_closed(&self.name));
        let failure = self.failure.clone();
        close_then(
            &cx.weak_entity(),
            window,
            cx,
            move |_, _, window, cx| match failure {
                Some(why) => warn(why, window, cx),
                None => say(says, window, cx),
            },
        );
    }

    /// Also if a program runs in it.
    pub(super) fn close_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Whom::Terminal(key) = self.whom.clone() else {
            return;
        };
        if self.phase != Phase::Open {
            return;
        }
        self.phase = Phase::Finishing;
        let says = key.of.has_closed(&self.name);
        order(
            move |machine| machine.close_terminal(&key),
            move |talk: &WeakEntity<Self>, answer, window, cx| {
                if let Err(failure) = answer {
                    let _ = talk.update(cx, |talk, cx| {
                        if talk.phase == Phase::Finishing {
                            talk.phase = Phase::Open;
                        }
                        cx.notify();
                    });
                    Told::failed(say!("The terminal is not closed."), &failure).tell(window, cx);
                } else if talk.upgrade().is_none() {
                    Told::done(says).tell(window, cx);
                } else if let Some(window) = window {
                    // While there is no way to it, nobody else says it.
                    let _ = talk.update(cx, |talk, cx| {
                        if talk.phase == Phase::Finishing {
                            talk.end(window, cx);
                        }
                    });
                }
            },
            window,
            cx,
        );
        cx.notify();
    }

    pub(super) fn with_terminal(
        &self,
        of: &TerminalOf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let theme = cx.theme().clone();
        let close = (self.phase == Phase::Open).then(|| {
            button("close-terminal", say!("Close the terminal"))
                .quiet()
                .on_click(cx.listener(|talk, _, window, cx| talk.close_terminal(window, cx)))
        });
        let note = Nook::read(cx).snapshot().note_about_terminal(of);
        let note = note.map(|says| {
            let says = words(says, 13., theme.body);
            div().flex_none().px(px(24.)).pb(px(12.)).child(says)
        });
        let card = self.terminal_card(window, cx).flex_1();
        let card = div().flex().flex_1().min_h_0().px(px(24.)).child(card);
        let stays = say!("The terminal stays open when you close this window.");
        let buttons = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(18.))
            .h(px(64.))
            .px(px(24.))
            .children(close)
            .child(div().flex_1())
            .child(words(stays, 12.5, theme.dim));
        let all = note.into_iter().chain([card, buttons]);
        all.map(IntoElement::into_any_element).collect()
    }
}
