//! The settings that this device takes over from the app on the computer: what would change is told
//! first, and the app in Swift keeps it.

use nook_app_link::Chosen;
use nook_app_model::nook_client::ui_settings::{Appearance, Value, What};
use nook_words::{Language, say};

use crate::Problem;
use crate::computer::Computer;

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum Shade {
    System,
    Light,
    Dark,
}

/// What the person has chosen on this device, of what an app on a computer has too.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct OwnSettings {
    /// The tag. `None` is that of the system.
    pub language: Option<String>,
    pub shade: Shade,
    /// The mark of what works turns.
    pub moves: bool,
}

#[derive(Debug, PartialEq, Eq, uniffi::Record)]
pub struct SettingChange {
    pub name: String,
    pub old: String,
    pub new: String,
}

#[derive(Debug, PartialEq, Eq, uniffi::Record)]
pub struct TakeOver {
    /// Above the changes, or that there are none.
    pub says: String,
    pub changes: Vec<SettingChange>,
    /// What this device has after it.
    pub then: OwnSettings,
}

#[uniffi::export]
impl Computer {
    /// What would change if this device took over what the person has chosen in the app there, which
    /// is asked for it now. It blocks.
    pub fn settings_to_take(&self, own: &OwnSettings) -> Result<TakeOver, Problem> {
        drop(self.remote.connect()?);
        let computer = self.remote.record().name;
        let silent = || {
            Problem::new(say!(
                "The app on {computer} does not tell its settings.",
                computer
            ))
        };
        let chosen = self.remote.chosen().ok_or_else(silent)?;
        Ok(own.take(&chosen, &computer))
    }
}

impl Computer {
    /// The name of the button. `None` if the app there does not tell its settings, or if there is no
    /// way to it now.
    pub(crate) fn take_over(&self) -> Option<String> {
        self.remote.chosen()?;
        let computer = self.remote.record().name;
        Some(say!("Take over from {computer}", computer))
    }
}

impl OwnSettings {
    fn take(&self, chosen: &Chosen, computer: &str) -> TakeOver {
        let mut then = self.clone();
        let mut changes = Vec::new();
        for (setting, new) in chosen.values() {
            let old = self.value(new);
            if old != new {
                then.set(new);
                changes.push(SettingChange {
                    name: What::Setting(setting).name(),
                    old: old.shown().to_owned(),
                    new: new.shown().to_owned(),
                });
            }
        }
        let says = if changes.is_empty() {
            say!(
                "This device and {computer} have the same settings.",
                computer
            )
        } else {
            say!("This changes here:").to_owned()
        };
        TakeOver {
            says,
            changes,
            then,
        }
    }

    /// Of the same setting as the `other` one.
    fn value(&self, other: Value) -> Value {
        match other {
            Value::On(_) => Value::On(self.moves),
            Value::Language(_) => {
                Value::Language(self.language.as_deref().and_then(Language::of_tag))
            }
            Value::Appearance(_) => Value::Appearance(match self.shade {
                Shade::System => Appearance::System,
                Shade::Light => Appearance::Light,
                Shade::Dark => Appearance::Dark,
            }),
        }
    }

    fn set(&mut self, value: Value) {
        match value {
            Value::On(moves) => self.moves = moves,
            Value::Language(language) => self.language = language.map(|it| it.tag().to_owned()),
            Value::Appearance(appearance) => {
                self.shade = match appearance {
                    Appearance::System => Shade::System,
                    Appearance::Light => Shade::Light,
                    Appearance::Dark => Shade::Dark,
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use nook_app_model::nook_client::ui_settings::{InUse, Interface, Look};

    use super::*;

    fn there(text: &str) -> Chosen {
        Chosen::of(&InUse::begin(&Look::Text(text.to_owned()), Interface::App).0)
    }

    #[test]
    fn a_person_sees_what_changes_and_gets_exactly_that() {
        let own = OwnSettings {
            language: None,
            shade: Shade::Dark,
            moves: true,
        };
        let chosen = there("[screen]\nlanguage = \"ja\"\nappearance = \"dark\"\nmotion = false");
        let taken = own.take(&chosen, "Studio");
        let change = |name: &str, old: &str, new: &str| SettingChange {
            name: name.to_owned(),
            old: old.to_owned(),
            new: new.to_owned(),
        };
        let expected = [
            change("Language", "Follow the system", "日本語"),
            change("Moving marks", "On", "Off"),
        ];
        assert_eq!(taken.changes, expected);
        let then = OwnSettings {
            language: Some("ja".to_owned()),
            shade: Shade::Dark,
            moves: false,
        };
        assert_eq!(taken.then, then);

        let again = then.take(&chosen, "Studio");
        assert_eq!(again.changes, []);
        assert_eq!(again.then, then);
        assert_eq!(again.says, "This device and Studio have the same settings.");
    }
}
