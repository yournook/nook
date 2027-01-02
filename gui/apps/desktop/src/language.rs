//! The language of the app, as the system has it or as the person wants it.

use gpui::{App, Global};
use nook_words::Language;
use objc2_foundation::NSLocale;

/// What the app speaks now.
pub struct Spoken(pub Language);

impl Global for Spoken {}

/// From now on, for everything. `None` is that of the system.
pub fn speak(chosen: Option<Language>, cx: &mut App) {
    let language = chosen.unwrap_or_else(of_system);
    cx.set_global(Spoken(language));
    // All tests speak at the same time.
    if !cfg!(test) {
        nook_words::choose(language);
    }
}

fn of_system() -> Language {
    let preferred = NSLocale::preferredLanguages();
    Language::of_system(preferred.iter().map(|tag| tag.to_string()))
}
