//! What a person can change on the screen for the settings, and the text of the file after it.

use nook_words::say;

use super::edit::{self, has};
use super::keys::{KeyName, Keys, Sequence, as_written};
use super::{For, InUse, Interface, Look, Setting, UI_FILE, Value};

/// One thing that has a value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum What {
    Setting(Setting),
    Keys(KeyName),
}

/// It holds for both, and for only one if that has a line of its own already.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Change {
    Set(Setting, Value),
    Keys {
        name: KeyName,
        keys: Vec<Sequence>,
        /// These have the key no more then.
        from: Vec<KeyName>,
    },
    /// From now on, a change of it holds for only this one.
    OnlyHere(What),
    /// The other one gets the value that this one has, and a change holds for both again.
    UseTheSame(What),
    ToDefault(KeyName),
    AllKeysToDefault,
    /// This one gets every value of the other one.
    TakeOver,
}

/// One value that a [`Change`] gives this interface.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Differs {
    pub name: String,
    pub old: String,
    pub new: String,
}

impl What {
    fn all() -> impl Iterator<Item = Self> {
        let settings = Setting::ALL.into_iter().map(Self::Setting);
        settings.chain(Keys::names().map(Self::Keys))
    }

    fn path(self, of: For) -> Vec<&'static str> {
        let own = match of {
            For::Both => None,
            For::Only(interface) => Some(interface.table()),
        };
        let (table, window, key) = match self {
            Self::Setting(setting) => {
                let (table, key) = setting.name();
                (table, None, key)
            }
            Self::Keys(KeyName { window, action }) => ("keys", Some(window.name()), action.verb()),
        };
        let mut path: Vec<_> = own.into_iter().chain([table]).chain(window).collect();
        path.push(key);
        path
    }

    /// As the file has it.
    fn value(self, settings: &InUse) -> String {
        match self {
            Self::Setting(setting) => settings.value(setting).to_string(),
            Self::Keys(name) => as_written(settings.keys().of_name(name)),
        }
    }

    /// A key with cmd, which no terminal sends.
    fn is_only_for_the_app(self, settings: &InUse) -> bool {
        match self {
            Self::Setting(_) => false,
            Self::Keys(name) => settings.keys().of_name(name).iter().any(Sequence::has_cmd),
        }
    }
}

pub(super) struct Text {
    text: String,
    own: Interface,
}

impl Text {
    pub(super) fn new(text: &str, own: Interface) -> Self {
        Self {
            text: text.to_owned(),
            own,
        }
    }

    fn read_by(&self, interface: Interface) -> (InUse, Vec<String>) {
        InUse::begin(&Look::Text(self.text.clone()), interface)
    }

    fn here(&self) -> InUse {
        self.read_by(self.own).0
    }

    pub(super) fn has_line(&self, of: For, what: What) -> bool {
        has(&self.text, &what.path(of))
    }

    /// Where a change of it goes.
    pub(super) fn place_of(&self, what: What) -> For {
        let own = For::Only(self.own);
        if self.has_line(own, what) {
            own
        } else {
            For::Both
        }
    }

    fn write(&mut self, of: For, what: What, value: Option<&str>) -> Result<(), String> {
        self.text = edit::with(&self.text, &what.path(of), value).ok_or_else(|| {
            say!(
                "nook cannot change {name} in the form that {file} has. Change it there",
                name = what.path(of).join("."),
                file = UI_FILE,
            )
        })?;
        Ok(())
    }

    fn remove_everywhere(&mut self, what: What) -> Result<(), String> {
        for interface in [Interface::Terminal, Interface::App] {
            self.write(For::Only(interface), what, None)?;
        }
        Ok(())
    }

    /// Nothing that this makes wrong is ever written.
    pub(super) fn after(mut self, change: &Change) -> Result<String, String> {
        // What is no TOML cannot be changed, and the first problem says why.
        if let Err(problem) = super::read(&self.text, self.own) {
            return Err(problem.to_string());
        }
        let both = [self.own, self.own.other()];
        // What one of them has from the other can have the same wrong with it.
        let before = both.map(|it| self.read_by(it).1).concat();
        self.change(change)?;
        for interface in both {
            if let Some(new) = first_new(&before, self.read_by(interface).1) {
                return Err(new);
            }
        }
        Ok(self.text)
    }

    fn change(&mut self, change: &Change) -> Result<(), String> {
        match change {
            Change::Set(setting, value) => {
                let what = What::Setting(*setting);
                self.write(self.place_of(what), what, Some(&value.to_string()))
            }
            Change::Keys { name, keys, from } => self.give(*name, keys, from),
            Change::OnlyHere(what) => {
                let value = what.value(&self.here());
                self.write(For::Only(self.own), *what, Some(&value))
            }
            Change::UseTheSame(what) => self.share(*what),
            Change::ToDefault(name) => {
                let what = What::Keys(*name);
                let place = self.place_of(what);
                self.write(place, what, None)?;
                let here = self.here();
                let default = name.default_in(here.keys());
                if here.keys().of_name(*name) == default {
                    return Ok(());
                }
                // The line for both says something else, or another one has the key.
                self.write(place, what, Some(&as_written(&default)))
            }
            Change::AllKeysToDefault => {
                for name in Keys::names().map(What::Keys) {
                    self.write(For::Only(self.own), name, None)?;
                    self.write(For::Both, name, None)?;
                }
                Ok(())
            }
            Change::TakeOver => self.take_over(),
        }
    }

    fn give(&mut self, name: KeyName, keys: &[Sequence], from: &[KeyName]) -> Result<(), String> {
        let settings = self.here();
        for other in from {
            let mut left = settings.keys().of_name(*other).to_vec();
            left.retain(|its| !{ keys.iter() }.any(|key| name.takes(*key, *other, *its)));
            let what = What::Keys(*other);
            self.write(self.place_of(what), what, Some(&as_written(&left)))?;
        }
        let what = What::Keys(name);
        self.write(self.place_of(what), what, Some(&as_written(keys)))
    }

    fn share(&mut self, what: What) -> Result<(), String> {
        let here = self.here();
        if what.is_only_for_the_app(&here) {
            return Err(
                say!("A terminal never sends cmd, so only the app can have this key").to_owned(),
            );
        }
        let wanted = what.value(&here);
        self.remove_everywhere(what)?;
        if what.value(&self.here()) != wanted {
            self.write(For::Both, what, Some(&wanted))?;
        }
        Ok(())
    }

    fn take_over(&mut self) -> Result<(), String> {
        let there = self.read_by(self.own.other()).0;
        let stays = |what: &What| what.is_only_for_the_app(&there);
        for what in What::all() {
            self.write(For::Only(self.own), what, None)?;
            if !stays(&what) {
                self.write(For::Only(self.own.other()), what, None)?;
            }
        }
        let differs = |this: &Self, is_home: bool| -> Vec<What> {
            let here = this.here();
            What::all()
                .filter(|what| what.is_home() == is_home && !stays(what))
                .filter(|what| what.value(&here) != what.value(&there))
                .collect()
        };
        // A window has what all windows have, unless it has a line of its own.
        for is_home in [true, false] {
            for what in differs(self, is_home) {
                self.write(For::Both, what, Some(&what.value(&there)))?;
            }
        }
        Ok(())
    }
}

impl What {
    fn is_home(self) -> bool {
        match self {
            Self::Setting(_) => true,
            Self::Keys(name) => name.is_home(),
        }
    }
}

/// Lines move, so a problem is the same if it says the same of another line.
fn first_new(before: &[String], now: Vec<String>) -> Option<String> {
    let without_lines = |text: &str| -> String {
        let words = text.split(' ').map(|word| {
            let number = word.trim_end_matches([',', ':', '.']);
            let is_number = !number.is_empty() && number.chars().all(|it| it.is_ascii_digit());
            if is_number { "" } else { word }
        });
        words.collect::<Vec<_>>().join(" ")
    };
    let mut before: Vec<_> = before.iter().map(|it| without_lines(it)).collect();
    now.into_iter().find(|it| {
        let it = without_lines(it);
        match before.iter().position(|old| *old == it) {
            Some(at) => {
                before.swap_remove(at);
                false
            }
            None => true,
        }
    })
}

/// What `change` gives this interface.
pub(super) fn preview(text: &str, own: Interface, change: &Change) -> Result<Vec<Differs>, String> {
    let before = Text::new(text, own);
    let old = before.here();
    let new = Text::new(&before.after(change)?, own).here();
    let settings = Setting::ALL.into_iter();
    let settings = settings.filter(|&it| old.value(it) != new.value(it));
    let keys = old.keys().changed(new.keys());
    let keys = keys.into_iter().map(|(name, _)| What::Keys(name));
    let all = settings.map(What::Setting).chain(keys);
    let all = all.filter(|what| what.is_for(own));
    Ok(all
        .map(|what| Differs {
            name: what.whole_name(),
            old: what.shown(&old),
            new: what.shown(&new),
        })
        .collect())
}

#[cfg(test)]
mod tests;
