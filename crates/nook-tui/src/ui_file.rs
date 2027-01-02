//! A change of `~/.nook/ui.toml` applies at once, and the terminal UI says what it took and what is
//! wrong.

use std::env;

use nook_protocol::config::Notify;
use nook_protocol::text::one_line;
use nook_words::{Language, say};

use crate::app::{App, Bottom};
use crate::keys::label;
use nook_client::ui_settings::{InUse, Interface, Look, Said, Setting, UI_FILE};

/// That of the terminal, as each program in it finds it out.
fn language_of_system() -> Language {
    Language::of_system(system_says(|name| env::var(name).ok()))
}

/// The first of these that says something counts alone.
fn system_says(variable: impl Fn(&str) -> Option<String>) -> Option<String> {
    let mut said = ["LC_ALL", "LC_MESSAGES", "LANG"]
        .into_iter()
        .filter_map(variable);
    said.find(|it| !it.is_empty())
}

impl App {
    pub(crate) fn begin_with_settings(&mut self, look: &Look) {
        *self.settings = InUse::begin(look, Interface::Terminal).0;
        self.show_settings_of(look);
        self.use_settings();
        // Only now is it known in which language to say this.
        let (_, wrong) = InUse::begin(look, Interface::Terminal);
        if let Some(wrong) = first_of(&wrong) {
            self.bottom = Bottom::Wrong(wrong);
        }
    }

    /// What was written by the window needs no message, because the person sees it there.
    pub(crate) fn take_settings(&mut self, look: &Look) -> Said {
        self.show_settings_of(look);
        let said = self.settings.change(look);
        self.use_settings();
        // Their text can name keys.
        self.settle_details();
        said
    }

    /// What there is to say takes the place only of what was said about the file before, because
    /// the user may not have read anything else yet.
    pub(crate) fn settings_changed(&mut self, look: &Look) {
        let keys = self.settings.keys().clone();
        let said = self.take_settings(look);
        if let Bottom::Message(text) | Bottom::Done { text, .. } | Bottom::Wrong(text) =
            &self.bottom
            && { said.took_keys.iter() }
                .any(|(it, _)| names(text, &label(&keys.on(it.window), it.action)))
        {
            // It would tell the user to press a key that does something else by now.
            self.bottom = Bottom::Keys;
        }
        let is_new = message(&said).is_some();
        if is_new
            && let Bottom::Wrong(text) | Bottom::Done { text, .. } = &self.bottom
            // Each of these begins with it in every language.
            && text.starts_with(UI_FILE)
        {
            self.bottom = Bottom::Keys;
        }
        self.about_settings = Some(Box::new(match self.about_settings.take() {
            Some(before) => before.and_then(said),
            None => said,
        }));
        self.say_what_waited();
    }

    /// What nobody was told yet about the changes of the file.
    pub(crate) fn take_about_settings(&mut self) -> Option<Bottom> {
        message(&*self.about_settings.take()?)
    }

    fn use_settings(&mut self) {
        let settings = &self.settings;
        self.notifier.settings = Notify {
            desktop: settings.is_on(Setting::Desktop),
            sound: settings.is_on(Setting::Sound),
        };
        self.clipboard.copies = settings.is_on(Setting::Copy);
        self.has_motion = settings.is_on(Setting::Motion);
        (self.speaks)(settings.language().unwrap_or_else(language_of_system));
    }
}

/// As a word, or as two if it is two keys.
fn names(text: &str, key: &str) -> bool {
    let words = text.split_whitespace();
    let words: Vec<_> = words.map(|it| it.trim_end_matches(['.', ','])).collect();
    let key: Vec<_> = key.split_whitespace().collect();
    !key.is_empty() && words.windows(key.len()).any(|it| it == key)
}

/// One row has no room for all.
fn first_of(wrong: &[String]) -> Option<String> {
    let (first, others) = wrong.split_first()?;
    let first = one_line(first);
    Some(match others.len() {
        0 => format!("{first}."),
        more => say!("{first}. `nook ui` lists {more} more.", first, more),
    })
}

fn message(said: &Said) -> Option<Bottom> {
    let settings = said.took.iter();
    let settings = settings.map(|(setting, value)| format!("{setting} = {value}"));
    let keys = said.took_keys.iter();
    let keys = keys.map(|(name, keys)| format!("{name} = {keys}"));
    let took = settings.chain(keys).collect::<Vec<_>>().join(", ");
    if let Some(wrong) = first_of(&said.wrong) {
        return Some(Bottom::Wrong(if took.is_empty() {
            wrong
        } else {
            say!("{wrong} New: {took}.", wrong, took)
        }));
    }
    if !took.is_empty() {
        return Some(Bottom::done(say!(
            "{file} has changed: {took}.",
            file = UI_FILE,
            took,
        )));
    }
    { said.is_right_again }
        .then(|| Bottom::done(say!("{file} has no mistake anymore.", file = UI_FILE,)))
}

#[cfg(test)]
mod tests;
