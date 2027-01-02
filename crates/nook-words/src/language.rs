use std::cell::Cell;
use std::sync::atomic::{AtomicUsize, Ordering};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Language {
    English,
    Japanese,
    Spanish,
    French,
    German,
}

impl Language {
    /// In the order in which a person chooses.
    pub const ALL: [Self; 5] = [
        Self::English,
        Self::Japanese,
        Self::Spanish,
        Self::French,
        Self::German,
    ];

    /// How its own speakers write it, which no language translates.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::English => "English",
            Self::Japanese => "日本語",
            Self::Spanish => "Español",
            Self::French => "Français",
            Self::German => "Deutsch",
        }
    }

    /// Such as `ja`, which is also how settings keep it.
    #[must_use]
    pub fn tag(self) -> &'static str {
        match self {
            Self::English => "en",
            Self::Japanese => "ja",
            Self::Spanish => "es",
            Self::French => "fr",
            Self::German => "de",
        }
    }

    /// Of a tag such as `ja`, `ja-JP`, or `ja_JP.UTF-8`, as systems name what a person prefers.
    #[must_use]
    pub fn of_tag(tag: &str) -> Option<Self> {
        let language = tag.split(['-', '_', '.']).next()?;
        let mut all = Self::ALL.into_iter();
        all.find(|it| it.tag().eq_ignore_ascii_case(language))
    }

    /// The first one that nook has of those that a person prefers, as their system lists them.
    #[must_use]
    pub fn of_system<T: AsRef<str>>(tags: impl IntoIterator<Item = T>) -> Self {
        let mut known = tags
            .into_iter()
            .filter_map(|tag| Self::of_tag(tag.as_ref()));
        known.next().unwrap_or(Self::English)
    }

    fn comma(self) -> &'static str {
        match self {
            Self::English | Self::Spanish | Self::French | Self::German => ", ",
            Self::Japanese => "、",
        }
    }

    pub(crate) fn between_sentences(self) -> &'static str {
        match self {
            Self::English | Self::Spanish | Self::German => "; ",
            Self::French => "\u{202f}; ",
            Self::Japanese => "。",
        }
    }

    pub(crate) fn and(self) -> &'static str {
        match self {
            Self::English => " and ",
            Self::Japanese => "と",
            Self::Spanish => " y ",
            Self::French => " et ",
            Self::German => " und ",
        }
    }

    pub(crate) fn or(self) -> &'static str {
        match self {
            Self::English => " or ",
            Self::Japanese => "か",
            Self::Spanish => " o ",
            Self::French => " ou ",
            Self::German => " oder ",
        }
    }

    /// Whether a sentence begins with a capital letter. If not, letters at its beginning are a name.
    #[must_use]
    pub fn has_capitals(self) -> bool {
        !matches!(self, Self::Japanese)
    }

    /// Whether one of something is said in another way than many.
    #[must_use]
    pub fn has_plural(self) -> bool {
        !matches!(self, Self::Japanese)
    }
}

/// At the place of the language in [`Language::ALL`]. English is the first.
static CHOSEN: AtomicUsize = AtomicUsize::new(0);

thread_local! {
    static HERE: Cell<Option<Language>> = const { Cell::new(None) };
}

/// For the whole process, from the next text on.
pub fn choose(language: Language) {
    CHOSEN.store(language as usize, Ordering::Relaxed);
}

#[must_use]
pub fn chosen() -> Language {
    let here = HERE.get();
    here.unwrap_or_else(|| Language::ALL[CHOSEN.load(Ordering::Relaxed)])
}

/// Says everything in this language while `says` runs, on this thread only. An app needs it for
/// what it says to the daemon and not to the person, which is English.
pub fn with_language<T>(language: Language, says: impl FnOnce() -> T) -> T {
    struct Before(Option<Language>);

    impl Drop for Before {
        fn drop(&mut self) {
            HERE.set(self.0);
        }
    }

    let _before = Before(HERE.replace(Some(language)));
    says()
}

/// With a comma between them, such as `draft, behind main`.
pub fn list<T: Into<String>>(items: impl IntoIterator<Item = T>) -> String {
    joined(items, chosen().comma())
}

/// One after the other, each with its own full stop.
pub fn sentences<T: Into<String>>(items: impl IntoIterator<Item = T>) -> String {
    let between = match chosen() {
        Language::Japanese => "",
        Language::English | Language::Spanish | Language::French | Language::German => " ",
    };
    joined(items, between)
}

/// Such as `task 3 and task 4`.
pub fn and<T: Into<String>>(items: impl IntoIterator<Item = T>) -> String {
    joined(items, chosen().and())
}

/// With a capital letter, whatever marks go before it. A text stays as it is if its first word is a
/// name, which has a character that no word has, as in `test:`, `config.toml`, or `refs/heads/x`.
/// The product is always `nook`.
#[must_use]
pub fn sentence(said: &str) -> String {
    let mut words = said.split_whitespace();
    let first = words.find(|word| word.contains(char::is_alphanumeric));
    let is_word = |word: &&str| {
        let has_only_letters = |it: char| it.is_alphabetic() || matches!(it, '\'' | '’' | ',');
        word.starts_with(char::is_alphabetic)
            && word.chars().all(has_only_letters)
            && !word.starts_with("nook")
    };
    let first = first.filter(|_| chosen().has_capitals());
    let Some(at) = first.filter(is_word).and_then(|word| said.find(word)) else {
        return said.to_owned();
    };
    let (before, word) = said.split_at(at);
    let mut rest = word.chars();
    let capital = rest.next().into_iter().flat_map(char::to_uppercase);
    let capital: String = capital.collect();
    format!("{before}{capital}{}", rest.as_str())
}

/// A name of nook as it is within a sentence. In German, a noun keeps its capital letter there.
#[must_use]
pub fn within(name: &str) -> String {
    match chosen() {
        Language::German => name.to_owned(),
        _ => name.to_lowercase(),
    }
}

fn joined<T: Into<String>>(items: impl IntoIterator<Item = T>, between: &str) -> String {
    let items: Vec<String> = items.into_iter().map(Into::into).collect();
    items.join(between)
}

#[cfg(test)]
mod tests {
    use super::{Language, sentence, sentences, with_language, within};

    #[test]
    fn a_sentence_has_a_capital_letter_unless_a_name_is_first() {
        assert_eq!(sentence("a gate did not pass"), "A gate did not pass");
        assert_eq!(sentence("nook could not push it"), "nook could not push it");
        assert_eq!(sentence("test: failed"), "test: failed");
        assert_eq!(sentence("✓ passed"), "✓ Passed");
        assert_eq!(sentence("échouée"), "Échouée");
        assert_eq!(sentence("l’agent travaille"), "L’agent travaille");
        assert_eq!(sentence("don't stop"), "Don't stop");
        assert_eq!(sentence("first, this"), "First, this");
        assert_eq!(sentence("'main' is gone"), "'main' is gone");
        assert_eq!(sentence("…"), "…");
        let said = with_language(Language::Japanese, || sentence("mainと衝突"));
        assert_eq!(said, "mainと衝突");
    }

    #[test]
    fn japanese_has_no_space_between_sentences() {
        assert_eq!(sentences(["One.", "Two."]), "One. Two.");
        let said = with_language(Language::Japanese, || sentences(["一。", "二。"]));
        assert_eq!(said, "一。二。");
    }

    #[test]
    fn only_a_german_noun_keeps_its_capital_letter_within_a_sentence() {
        assert_eq!(within("Where it started"), "where it started");
        let said = with_language(Language::German, || within("Verlauf"));
        assert_eq!(said, "Verlauf");
    }

    #[test]
    fn only_japanese_has_no_capitals_and_no_plural() {
        for language in Language::ALL {
            let expected = language != Language::Japanese;
            assert_eq!(language.has_capitals(), expected, "{language:?}");
            assert_eq!(language.has_plural(), expected, "{language:?}");
        }
    }
}
