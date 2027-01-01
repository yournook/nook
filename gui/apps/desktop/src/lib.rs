//! nook for the Mac.

use gpui::App;

pub mod devices;
pub mod home;
pub mod keys;
pub mod nook;
pub mod notices;
pub mod screens;
pub mod shell;
pub mod ui;

/// What has to be there before the first window.
pub fn set_up(cx: &mut App) {
    if let Err(error) = ui::fonts::load(cx) {
        // The fonts of the system are then in their place.
        eprintln!("The fonts of the app cannot be read: {error:#}");
    }
    keys::bind(cx);
}
