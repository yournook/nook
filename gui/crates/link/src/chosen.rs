//! What a person has chosen in the app on the computer, for a device that wants the same.

use nook_app_model::nook_client::ui_settings::{Appearance, InUse, Setting, Value};
use nook_words::Language;
use serde::{Deserialize, Serialize};

const OF_SYSTEM: &str = "system";

/// Only what a device has too. A later app can leave something out or know another word, and the
/// rest counts then.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Chosen {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    language: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    appearance: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    motion: Option<bool>,
}

impl Chosen {
    #[must_use]
    pub fn of(app: &InUse) -> Self {
        let language = app.language().map_or(OF_SYSTEM, Language::tag);
        let appearance = match app.appearance() {
            Appearance::System => OF_SYSTEM,
            Appearance::Light => "light",
            Appearance::Dark => "dark",
        };
        Self {
            language: Some(language.to_owned()),
            appearance: Some(appearance.to_owned()),
            motion: Some(app.is_on(Setting::Motion)),
        }
    }

    /// Those that this device understands.
    #[must_use]
    pub fn values(&self) -> Vec<(Setting, Value)> {
        let language = self.language.as_deref().and_then(|word| match word {
            OF_SYSTEM => Some(Value::Language(None)),
            tag => Language::of_tag(tag).map(|it| Value::Language(Some(it))),
        });
        let appearance = self.appearance.as_deref().and_then(|word| match word {
            OF_SYSTEM => Some(Appearance::System),
            "light" => Some(Appearance::Light),
            "dark" => Some(Appearance::Dark),
            _ => None,
        });
        let all = [
            (Setting::Language, language),
            (Setting::Appearance, appearance.map(Value::Appearance)),
            (Setting::Motion, self.motion.map(Value::On)),
        ];
        let known = all.into_iter();
        known.filter_map(|(it, value)| Some((it, value?))).collect()
    }
}

#[cfg(test)]
mod tests {
    use nook_app_model::nook_client::ui_settings::{Interface, Look};

    use super::*;
    use crate::words::FromComputer;

    fn of(text: &str) -> Chosen {
        Chosen::of(&InUse::begin(&Look::Text(text.to_owned()), Interface::App).0)
    }

    #[test]
    fn a_device_gets_what_counts_in_the_app() {
        let text =
            "[screen]\nlanguage = \"ja\"\nmotion = false\n[gui.screen]\nappearance = \"dark\"";
        let wire = serde_json::to_string(&of(text)).unwrap();
        assert_eq!(
            wire,
            r#"{"language":"ja","appearance":"dark","motion":false}"#
        );
        let there: Chosen = serde_json::from_str(&wire).unwrap();
        let expected = [
            (Setting::Language, Value::Language(Some(Language::Japanese))),
            (Setting::Appearance, Value::Appearance(Appearance::Dark)),
            (Setting::Motion, Value::On(false)),
        ];
        assert_eq!(there.values(), expected);
        let untouched = of("").values();
        assert_eq!(untouched[0].1, Value::Language(None));
        assert_eq!(untouched[1].1, Value::Appearance(Appearance::System));
    }

    #[test]
    fn what_only_a_later_app_knows_is_left_out() {
        let wire = r#"{"language":"tlh","appearance":"sepia","motion":true,"size":"large"}"#;
        let there: Chosen = serde_json::from_str(wire).unwrap();
        assert_eq!(there.values(), [(Setting::Motion, Value::On(true))]);
    }

    #[test]
    fn an_older_app_tells_nothing_and_that_is_no_error() {
        let wire = r#"{"opened":{"name":"Studio","hosts":[]}}"#;
        let FromComputer::Opened { chosen, .. } = serde_json::from_str(wire).unwrap() else {
            panic!("it is opened");
        };
        assert_eq!(chosen, None);
        let words = FromComputer::Opened {
            name: "Studio".to_owned(),
            hosts: Vec::new(),
            chosen,
        };
        assert_eq!(serde_json::to_string(&words).unwrap(), wire);
    }
}
