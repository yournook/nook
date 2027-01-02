//! nook for the Mac.

#![expect(
    clippy::too_many_lines,
    reason = "a screen is read from top to bottom, as it is drawn"
)]

use gpui::App;

pub mod appearance;
pub mod devices;
#[cfg(test)]
mod fake;
pub mod home;
pub mod keys;
pub mod language;
mod mac;
pub mod machines;
pub mod menu_bar;
pub mod nook;
pub mod notices;
pub mod open_at;
pub mod screens;
pub mod settings;
pub mod shell;
pub mod told;
pub mod ui;
pub mod updates;
pub mod window;

/// What has to be there before the first window.
pub fn set_up(cx: &mut App) {
    if let Err(error) = ui::fonts::load(cx) {
        // The fonts of the system are then in their place.
        eprintln!("The fonts of the app cannot be read: {error:#}");
    }
    settings::begin(cx);
}
