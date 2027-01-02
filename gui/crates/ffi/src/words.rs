//! The texts that are written in Swift, and the language that the person has chosen.

use std::collections::HashMap;
use std::fmt::Display;

use nook_words::Language;

/// One that a person can choose.
#[derive(Debug, PartialEq, Eq, uniffi::Record)]
pub struct LanguageView {
    /// How it is kept.
    pub tag: String,
    /// How its own speakers write it.
    pub name: String,
}

#[uniffi::export]
fn languages() -> Vec<LanguageView> {
    let all = Language::ALL.into_iter().map(|it| LanguageView {
        tag: it.tag().to_owned(),
        name: it.name().to_owned(),
    });
    all.collect()
}

/// From the next text on, everything is said in the language that the person has `chosen`, or
/// without one in the first that they prefer on this device. Returns the tag of it.
#[uniffi::export]
fn choose_language(chosen: Option<String>, preferred: Vec<String>) -> String {
    let chosen = chosen.and_then(|it| Language::of_tag(&it));
    let language = chosen.unwrap_or_else(|| Language::of_system(preferred));
    nook_words::choose(language);
    language.tag().to_owned()
}

/// Says what Swift has written, with its values in the places of their names.
#[uniffi::export]
fn say_text(text: &str, values: &HashMap<String, String>) -> String {
    nook_words::say_text(text, &shown(values))
}

/// The same with a number, which the text calls `count`.
#[uniffi::export]
fn say_texts(one: &str, many: &str, count: u64, values: &HashMap<String, String>) -> String {
    nook_words::say_texts(one, many, count, &shown(values))
}

fn shown(values: &HashMap<String, String>) -> Vec<(&str, &dyn Display)> {
    { values.iter() }
        .map(|(name, value)| (name.as_str(), value as &dyn Display))
        .collect()
}
