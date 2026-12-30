//! The settings of `~/.nook/ui.toml` in the terminal UI, which watches that file: a change
//! applies at once, and the UI says what it took and what is wrong.

use std::sync::mpsc::Sender;
use std::thread;
use std::time::Duration;

use nook_protocol::config::Notify;
use nook_protocol::paths::NookDir;
use nook_protocol::text::one_line;

use crate::Message;
use crate::ReadOldPlace;
use crate::app::{App, Bottom};
use crate::keys::label;
use crate::ui_settings::{InUse, Look, OldPlace, Said, Setting, UI_FILE, look};

/// How long it is from one look at the file to the next.
const PAUSE: Duration = Duration::from_millis(500);

/// Tells a change from a file that somebody is still writing.
#[derive(Debug)]
struct Watch {
    /// What the UI was told last.
    told: Look,
    /// What the last look found.
    last: Look,
}

impl Watch {
    /// Takes in a look, and returns it if the UI has to be told: it is new, and the one before
    /// found the same.
    fn next(&mut self, now: Look) -> Option<Look> {
        if now != self.last {
            self.last = now;
            return None;
        }
        if now == self.told {
            return None;
        }
        self.told = now.clone();
        Some(now)
    }
}

/// Tells `sender` each change of the file after `told`, until the UI is gone.
pub(crate) fn watch(nook: &NookDir, old_place: ReadOldPlace, told: Look, sender: &Sender<Message>) {
    let last = told.clone();
    let mut watch = Watch { told, last };
    loop {
        thread::sleep(PAUSE);
        if let Some(now) = watch.next(look(nook)) {
            let message = Message::Settings(now, old_place(nook));
            if sender.send(message).is_err() {
                return;
            }
        }
    }
}

impl App {
    /// Uses the settings that there are when the UI starts. Says what is wrong with them, and
    /// that some are in the old place.
    pub(crate) fn begin_with_settings(&mut self, look: &Look, old: OldPlace) {
        let (settings, wrong) = InUse::begin(look, old);
        let old_place = settings.about_the_old_place().map(Bottom::Message);
        *self.settings = settings;
        self.use_settings();
        if let Some(wrong) = first_of(&wrong) {
            self.bottom = Bottom::Wrong(wrong);
        }
        if self.bottom == Bottom::Keys {
            self.bottom = old_place.unwrap_or(Bottom::Keys);
        } else {
            self.later = old_place;
        }
    }

    /// Uses the file as it is now. What there is to say takes the place only of what was said
    /// about the file before, because the user may not have read anything else yet.
    pub(crate) fn settings_changed(&mut self, look: &Look, old: OldPlace) {
        let advice = self.settings.about_the_old_place().map(Bottom::Message);
        let keys = self.settings.keys().clone();
        let said = self.settings.change(look, old);
        self.use_settings();
        // Their text can name keys.
        self.settle_details();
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
            && text.starts_with(UI_FILE)
        {
            self.bottom = Bottom::Keys;
        }
        // It has been followed, or is about other tables now.
        let advice_now = self.settings.about_the_old_place().map(Bottom::Message);
        if advice.is_some() && advice != advice_now {
            if Some(&self.bottom) == advice.as_ref() {
                self.bottom = advice_now.clone().unwrap_or(Bottom::Keys);
            }
            if self.later == advice {
                self.later = advice_now;
            }
        }
        self.about_settings = Some(Box::new(match self.about_settings.take() {
            Some(before) => before.and_then(said),
            None => said,
        }));
        self.say_what_waited();
    }

    /// What there is to say about the changes of the file that nobody was told yet.
    pub(crate) fn take_about_settings(&mut self) -> Option<Bottom> {
        message(&*self.about_settings.take()?)
    }

    /// Gives each part that keeps its own setting the one in use.
    fn use_settings(&mut self) {
        let settings = &self.settings;
        self.notifier.settings = Notify {
            desktop: settings.is_on(Setting::Desktop),
            sound: settings.is_on(Setting::Sound),
        };
        self.clipboard.copies = settings.is_on(Setting::Copy);
        self.has_motion = settings.is_on(Setting::Motion);
    }
}

/// Whether `text` has `key` as a word, or as two if it is two keys.
fn names(text: &str, key: &str) -> bool {
    let words = text.split_whitespace();
    let words: Vec<_> = words.map(|it| it.trim_end_matches(['.', ','])).collect();
    let key: Vec<_> = key.split_whitespace().collect();
    !key.is_empty() && words.windows(key.len()).any(|it| it == key)
}

/// The first thing that is wrong, and how many more there are. One row has no room for all.
fn first_of(wrong: &[String]) -> Option<String> {
    let (first, others) = wrong.split_first()?;
    let first = one_line(first);
    Some(match others.len() {
        0 => format!("{first}."),
        more => format!("{first}. `nook ui` lists {more} more."),
    })
}

/// What to say about a change of the file, if anything.
fn message(said: &Said) -> Option<Bottom> {
    let settings = said.took.iter();
    let settings = settings.map(|(setting, is_on)| format!("{setting} = {is_on}"));
    let keys = said.took_keys.iter();
    let keys = keys.map(|(name, keys)| format!("{name} = {keys}"));
    let took = settings.chain(keys).collect::<Vec<_>>().join(", ");
    if let Some(wrong) = first_of(&said.wrong) {
        return Some(Bottom::Wrong(if took.is_empty() {
            wrong
        } else {
            format!("{wrong} New: {took}.")
        }));
    }
    if !took.is_empty() {
        return Some(Bottom::done(format!("{UI_FILE} has changed: {took}.")));
    }
    { said.is_right_again }.then(|| Bottom::done(format!("{UI_FILE} has no mistake anymore.")))
}

#[cfg(test)]
mod tests;
