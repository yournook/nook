//! Light or dark, as the system has it or as the person wants it.

use gpui::{App, WindowAppearance};
use nook_app_model::nook_client::ui_settings::Appearance;

use crate::settings::in_use;
use crate::ui::theme::Theme;

/// For every window, at once.
pub fn show(cx: &mut App) {
    // The system draws the edge of a window and its lists.
    cx.set_window_appearance(match in_use(cx).appearance() {
        Appearance::System => None,
        Appearance::Light => Some(WindowAppearance::Light),
        Appearance::Dark => Some(WindowAppearance::Dark),
    });
    follow(cx.window_appearance(), cx);
}

/// What the system has counts only if the person chose nothing.
pub fn follow(system: WindowAppearance, cx: &mut App) {
    cx.set_global(match in_use(cx).appearance() {
        Appearance::System => Theme::of(system),
        Appearance::Light => Theme::light(),
        Appearance::Dark => Theme::dark(),
    });
    cx.refresh_windows();
}
