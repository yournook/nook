//! Two keys one after the other, such as `i p`. GPUI waits for the second one. This says what it can
//! be, and lets any other key do nothing.

use gpui::{App, Context, Keystroke, Subscription, Window};
use nook_app_model::TaskKey;
use nook_app_model::nook_client::ui_settings::{self, Key, KeyAction, Screen};
use nook_words::sentence;

use super::Shell;
use crate::keys;
use crate::settings::in_use;

/// The first of two keys was pressed.
pub(super) struct FirstKey {
    key: Keystroke,
    place: Option<ui_settings::Window>,
    /// What it was pressed for.
    chosen: Option<TaskKey>,
}

/// Forgets the first key.
pub(super) fn forget(window: &mut Window, cx: &mut App) {
    if let Some(focus) = window
        .focused(cx)
        .filter(|_| window.has_pending_keystrokes())
    {
        window.blur(cx);
        window.focus(&focus, cx);
    }
}

impl Shell {
    pub(super) fn heed_second_keys(cx: &mut Context<Self>) -> Subscription {
        let shell = cx.weak_entity();
        cx.intercept_keystrokes(move |event, window, cx| {
            let key = &event.keystroke;
            let pending = window.pending_input_keystrokes().map(<[_]>::to_vec);
            let Some(mut keys) = pending else {
                let first = FirstKey {
                    key: key.clone(),
                    place: keys::window_of(&event.context_stack),
                    chosen: None,
                };
                let _ = shell.update(cx, |shell, _| {
                    let chosen = shell.chosen.clone();
                    shell.first_key = Some(FirstKey { chosen, ..first });
                });
                return;
            };
            keys.push(key.clone());
            let bound = cx.key_bindings();
            let found = { bound.borrow() }.bindings_for_input(&keys, &event.context_stack);
            let (bindings, waits) = found;
            let is_same = shell.read_with(cx, |shell, _| {
                let first = shell.first_key.as_ref();
                first.is_some_and(|first| first.chosen == shell.chosen)
            });
            if is_same.unwrap_or(false) && (waits || !bindings.is_empty()) {
                return;
            }
            cx.stop_propagation();
            // Held, the first one comes again and again.
            if keys.first() != Some(key) {
                forget(window, cx);
            }
        })
    }

    /// What can follow the first key, with its own name.
    pub(super) fn what_follows(&self, window: &Window, cx: &App) -> Option<(String, Vec<Follows>)> {
        let first = self.first_key.as_ref()?;
        if !window.has_pending_keystrokes() {
            return None;
        }
        let place = first.place?;
        let key = keys::key_of(&first.key)?;
        let searches = self.searched(cx).is_some();
        let follows = in_use(cx).keys().after(screen_of(place), key, searches);
        let follows = follows.into_iter();
        let follows = follows.filter(|(_, action)| keys::does(*action, place).is_some());
        let follows: Vec<_> = follows.map(Follows::from).collect();
        (!follows.is_empty()).then(|| (key.to_string(), follows))
    }
}

pub(super) struct Follows {
    pub(super) key: String,
    pub(super) does: String,
}

impl From<(Key, KeyAction)> for Follows {
    fn from((key, action): (Key, KeyAction)) -> Self {
        Self {
            key: key.to_string(),
            does: sentence(action.label()),
        }
    }
}

fn screen_of(window: ui_settings::Window) -> Screen {
    match window {
        ui_settings::Window::Board => Screen::Board,
        ui_settings::Window::Details => Screen::Details,
        ui_settings::Window::Closed => Screen::Closed,
        ui_settings::Window::Talk => Screen::Talk,
        ui_settings::Window::Lead => Screen::Lead,
        ui_settings::Window::Terminal => Screen::Shell,
        ui_settings::Window::Projects => Screen::Projects,
    }
}

#[cfg(test)]
mod tests;
