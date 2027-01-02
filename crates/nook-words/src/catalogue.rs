use std::borrow::Cow;
use std::cmp::Reverse;
use std::collections::{BTreeSet, HashMap};
use std::fmt::Display;
use std::sync::OnceLock;

use serde::Deserialize;

use crate::language::{Language, chosen};
use crate::template::{self, Piece};

/// Each text is there with its English as the key. Of a text with a number, that is the one for
/// many. A note stands behind it.
type Catalogue = HashMap<String, Entry>;

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum Entry {
    Same(String),
    Counted { one: String, many: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Count {
    None,
    One,
    Many,
}

/// The file of a language. English has none.
fn source(language: Language) -> &'static str {
    match language {
        Language::English => "",
        Language::Japanese => include_str!("../languages/ja.toml"),
        Language::Spanish => include_str!("../languages/es.toml"),
        Language::French => include_str!("../languages/fr.toml"),
        Language::German => include_str!("../languages/de.toml"),
    }
}

/// A file that cannot be read is English then. A test reads all of them.
fn catalogue(language: Language) -> &'static Catalogue {
    static ALL: [OnceLock<Catalogue>; Language::ALL.len()] =
        [const { OnceLock::new() }; Language::ALL.len()];
    ALL[language as usize].get_or_init(|| toml::from_str(source(language)).unwrap_or_default())
}

/// What `text` is in the chosen language, with the names of its values.
#[must_use]
pub fn translation(text: &str) -> Option<&'static str> {
    counted(text, Count::Many)
}

#[must_use]
pub fn counted(text: &str, count: Count) -> Option<&'static str> {
    let language = chosen();
    if language == Language::English {
        return None;
    }
    let is_one = match count {
        // French counts nothing like one: `0 fichier`.
        Count::None => language == Language::French,
        Count::One => true,
        Count::Many => false,
    };
    Some(match catalogue(language).get(text)? {
        Entry::Same(said) => said,
        Entry::Counted { one, .. } if is_one => one,
        Entry::Counted { many, .. } => many,
    })
}

/// [`say!`](crate::say) for what is not written in Rust. The test that reads the sources knows
/// these texts too. A note stands behind the text, as in the catalogue.
#[must_use]
pub fn say_text(text: &str, values: &[(&str, &dyn Display)]) -> String {
    let said = translation(text).unwrap_or_else(|| without_note(text));
    template::fill(said, values)
}

/// The same for a text that depends on a number, which its forms call `count`.
#[must_use]
pub fn say_texts(one: &str, many: &str, count: u64, values: &[(&str, &dyn Display)]) -> String {
    let form = match count {
        0 => Count::None,
        1 => Count::One,
        _ => Count::Many,
    };
    let english = if form == Count::One { one } else { many };
    let said = counted(many, form).unwrap_or(english);
    let mut all: Vec<(&str, &dyn Display)> = vec![("count", &count)];
    all.extend(values);
    template::fill(said, &all)
}

/// What the daemon says in whole sentences, as its code has them. It records them in English.
const BY_DAEMON: &str = include_str!("../languages/daemon.txt");

/// What only earlier releases said. Their daemon can still run, and what they recorded stays.
const BY_EARLIER: &str = include_str!("../languages/daemon-earlier.txt");

/// One that the daemon can have said, and what it is in another language.
struct Sentence {
    english: Vec<Piece<'static>>,
    /// How much it says about where a text is from: whether it begins with words of its own, and
    /// then how many letters it has. A value at the beginning can hold another sentence.
    weight: (bool, usize),
    said: &'static str,
}

impl Sentence {
    fn new(english: &'static str, said: &'static str) -> Self {
        let letters = letters_in(english);
        let english = template::pieces(english);
        let begins_with_words = matches!(english.first(), Some(Piece::Words(_)));
        Self {
            english,
            weight: (begins_with_words, letters),
            said,
        }
    }
}

/// The one with the most weight is first.
fn sentences(language: Language) -> &'static [Sentence] {
    static ALL: [OnceLock<Vec<Sentence>>; Language::ALL.len()] =
        [const { OnceLock::new() }; Language::ALL.len()];
    ALL[language as usize].get_or_init(|| {
        let catalogue = catalogue(language);
        // The protocol says some for the daemon too, such as why a task waits.
        let others = catalogue.keys().map(String::as_str);
        let others = others.filter(|key| letters_in(without_note(key)) >= FEWEST_LETTERS);
        let keys: BTreeSet<&str> = { BY_DAEMON.lines() }
            .chain(BY_EARLIER.lines())
            .chain(others)
            .collect();
        let all = keys.into_iter().filter_map(|key| {
            let Entry::Same(said) = catalogue.get(key)? else {
                return None;
            };
            Some(Sentence::new(without_note(key), said))
        });
        let mut all: Vec<_> = all.collect();
        all.sort_by_key(|it| Reverse(it.weight));
        all
    })
}

/// The daemon sends some texts as it said them, in English. One that is in the catalogue is said
/// again in the chosen language, with its values as they are. Anything else stays as it is, such
/// as what an agent or Git said, so this is only for what nook itself can have said.
///
/// The daemon adds to a sentence behind `; `. Each of the parts is then said on its own. Of a
/// commit, a person sees only the beginning, in each language.
#[must_use]
pub fn said_by_daemon(text: &str) -> Cow<'_, str> {
    match with_short_commits(text) {
        Cow::Borrowed(text) => said(text),
        Cow::Owned(text) => Cow::Owned(said(&text).into_owned()),
    }
}

fn with_short_commits(text: &str) -> Cow<'_, str> {
    let is_commit = |word: &str| {
        word.len() == 40
            && word
                .bytes()
                .all(|it| matches!(it, b'0'..=b'9' | b'a'..=b'f'))
    };
    let end = |it: char| ",.;:)".contains(it);
    let mut shown = Cow::Borrowed(text);
    for word in text.split_whitespace() {
        let word = word.trim_start_matches('(').trim_end_matches(end);
        if is_commit(word) {
            shown = Cow::Owned(shown.replace(word, &word[..7]));
        }
    }
    shown
}

fn said(text: &str) -> Cow<'_, str> {
    let language = chosen();
    if language == Language::English {
        return Cow::Borrowed(text);
    }
    let Some((sentence, values)) = the_one(sentences(language), text) else {
        return each_part(text);
    };
    let values = values
        .into_iter()
        .map(|(name, value)| (name, again(name, value)));
    let values: Vec<_> = values.collect();
    let shown = values
        .iter()
        .map(|(name, value)| (*name, value as &dyn Display));
    Cow::Owned(template::fill(sentence.said, &shown.collect::<Vec<_>>()))
}

/// The sentence that `text` was made from, with its values. `None` also if another one of the same
/// weight fits, because nobody can say then which of them it was.
fn the_one<'a, 'b>(
    all: &'a [Sentence],
    text: &'b str,
) -> Option<(&'a Sentence, Vec<(&'static str, &'b str)>)> {
    let mut fits = { all.iter() }
        .filter_map(|it| Some((it, template::read(&it.english, text)?)))
        .filter(|(_, values)| values.iter().all(|(name, value)| can_be(name, value)));
    let first = fits.next()?;
    let is_alone = fits
        .next()
        .is_none_or(|(other, _)| other.weight < first.0.weight);
    is_alone.then_some(first)
}

/// What the daemon has between two sentences.
const BETWEEN: &str = "; ";

/// Only a value that is a sentence goes on behind `; `. Else several that a comma is between
/// would be one.
fn can_be(name: &str, value: &str) -> bool {
    match name {
        "state" => !value.contains(", "),
        "id" => !value.contains(' '),
        _ => !value.contains(BETWEEN) || SENTENCES.contains(&name),
    }
}

/// As it was if nook knows none of them.
fn each_part(text: &str) -> Cow<'_, str> {
    let Some((first, rest)) = text.split_once(BETWEEN) else {
        return each_of_list(text);
    };
    // The last sentence can have a `; ` in one of its values.
    match (said(first), said(rest)) {
        (Cow::Borrowed(_), Cow::Borrowed(_)) => Cow::Borrowed(text),
        (first, rest) => Cow::Owned(format!("{first}{}{rest}", chosen().between_sentences())),
    }
}

/// The daemon puts a comma between several that are short, such as the tasks that still run.
fn each_of_list(text: &str) -> Cow<'_, str> {
    const COMMA: &str = ", ";
    if !text.contains(COMMA) {
        return Cow::Borrowed(text);
    }
    let all: Vec<_> = text.split(COMMA).map(said).collect();
    if all.iter().any(|it| matches!(it, Cow::Borrowed(_))) {
        return Cow::Borrowed(text);
    }
    Cow::Owned(crate::list(all))
}

/// The names of the values that are sentences, or that can have a command with a `; ` in them.
const SENTENCES: [&str; 6] = ["how", "why", "change", "note", "reason", "did"];

/// Some values are words of the daemon too, and their names say which.
fn again(name: &str, value: &str) -> String {
    match name {
        "state" | "before" | "after" | "now" | "had" => {
            translation(value).unwrap_or(value).to_owned()
        }
        "how" | "why" | "change" | "does" | "reason" => said(value).into_owned(),
        "weaker" => each_change(value),
        "tasks" | "whose" | "open" => tasks(value).unwrap_or_else(|| value.to_owned()),
        _ => value.to_owned(),
    }
}

/// What became weaker in a test. The daemon joins several with an `and`.
fn each_change(value: &str) -> String {
    let all: Vec<_> = value.split(" and ").map(said).collect();
    if all.iter().any(|it| matches!(it, Cow::Borrowed(_))) {
        return said(value).into_owned();
    }
    crate::list(all)
}

/// Such as `task 3 and task 4`. `None` if it is something else, such as a branch.
fn tasks(value: &str) -> Option<String> {
    let task = translation("task {id}")?;
    let joined = |between: &str, new: &str| {
        let all = value.split(between).map(|it| {
            let id = it.strip_prefix("task ")?;
            let is_id = !id.is_empty() && id.bytes().all(|it| it.is_ascii_digit());
            is_id.then(|| template::fill(task, &[("id", &id)]))
        });
        let all: Option<Vec<_>> = all.collect();
        Some(all?.join(new))
    };
    joined(" and ", chosen().and()).or_else(|| joined(" or ", chosen().or()))
}

fn without_note(key: &str) -> &str {
    key.split_once(NOTE).map_or(key, |(english, _)| english)
}

/// Between a text and its note.
const NOTE: &str = " | ";

/// Besides its values. A text with fewer, such as `{what}: {detail}`, can be one of somebody else.
const FEWEST_LETTERS: usize = 10;

fn letters_in(template: &str) -> usize {
    let pieces = template::pieces(template);
    let words = pieces.iter().filter_map(|piece| match piece {
        Piece::Words(words) => Some(words.chars().filter(|it| it.is_alphabetic()).count()),
        Piece::Value(_) => None,
    });
    words.sum()
}

#[cfg(test)]
mod tests;
