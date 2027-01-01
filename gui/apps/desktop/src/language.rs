//! The language of the app, as the system has it or as the person wants it for this app.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use gpui::{App, Global};
use nook_words::Language;
use objc2_foundation::NSLocale;

use crate::home::keep;
use crate::keys;

struct Chosen {
    /// `None` as the system.
    language: Option<Language>,
    file: PathBuf,
}

impl Global for Chosen {}

/// Before the first text. The file is one of the own files of the app, like that of the appearance.
pub fn start(files: &Path, cx: &mut App) {
    let file = files.join("language");
    let language = read(&file);
    cx.set_global(Chosen { language, file });
    speak(cx);
}

fn read(file: &Path) -> Option<Language> {
    Language::of_tag(fs::read_to_string(file).ok()?.trim())
}

#[must_use]
pub fn chosen(cx: &App) -> Option<Language> {
    cx.try_global::<Chosen>()?.language
}

/// At once, for everything. It fails if it is not kept for the next time.
pub fn choose(language: Option<Language>, cx: &mut App) -> io::Result<()> {
    cx.global_mut::<Chosen>().language = language;
    speak(cx);
    let tag = language.map_or("system", Language::tag);
    keep(&cx.global::<Chosen>().file, tag)
}

fn speak(cx: &mut App) {
    let of_system = || {
        let preferred = NSLocale::preferredLanguages();
        Language::of_system(preferred.iter().map(|tag| tag.to_string()))
    };
    nook_words::choose(chosen(cx).unwrap_or_else(of_system));
    keys::set_menus(cx);
    cx.refresh_windows();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_in_the_file_is_a_language_or_that_of_the_system() {
        let files = tempfile::tempdir().unwrap();
        let file = files.path().join("of the app/language");
        assert_eq!(read(&file), None);
        for (kept, is) in [
            ("ja", Some(Language::Japanese)),
            ("en\n", Some(Language::English)),
            ("system", None),
            ("", None),
        ] {
            keep(&file, kept).unwrap();
            assert_eq!(read(&file), is, "{kept:?}");
        }
    }
}
