use proptest::collection::vec;
use proptest::prelude::*;
use proptest::sample::select;

use super::{lines, one_line, shell_word};

#[test]
fn text_cannot_control_the_terminal() {
    let text = "a\u{1b}[2Jb\u{202e}c\r\nd\n";
    assert_eq!(one_line(text), "a\\u{1b}[2Jb\\u{202e}c\\u{d} d");
    assert_eq!(lines(text), "a\\u{1b}[2Jb\\u{202e}c\\u{d}\nd\n");
}

#[test]
fn other_text_stays_as_it_is() {
    assert_eq!(
        one_line("変更 e\u{301} 👩\u{200d}💻"),
        "変更 e\u{301} 👩\u{200d}💻"
    );
}

#[test]
fn a_word_for_a_shell_does_nothing_but_be_one() {
    for (text, expected) in [
        ("shop", "'shop'"),
        ("$(id) `id` \"a\" \\", "'$(id) `id` \"a\" \\'"),
        ("Mika's; id", r"'Mika'\''s; id'"),
    ] {
        assert_eq!(shell_word(text), expected);
    }
}

/// The characters with the property `Bidi_Control` of Unicode.
const CHANGE_DIRECTION: &str = "\u{61c}\u{200e}\u{200f}\u{202a}\u{202b}\u{202c}\u{202d}\u{202e}\
                                \u{2066}\u{2067}\u{2068}\u{2069}";

proptest! {
    #[test]
    fn any_text_becomes_safe_and_only_what_is_unsafe_changes(
        chars in vec(
            prop_oneof![
                any::<char>(),
                select(vec!['\n', '\r', '\t', ' ', '\u{1b}', '\u{9b}']),
                select(CHANGE_DIRECTION.chars().collect::<Vec<_>>()),
            ],
            0..12,
        ),
    ) {
        let text = String::from_iter(&chars);
        let is_safe = |char: &char| !char.is_control() && !CHANGE_DIRECTION.contains(*char);
        prop_assert!(one_line(&text).chars().all(|char| is_safe(&char)));
        prop_assert!(lines(&text).chars().all(|char| char == '\n' || is_safe(&char)));
        prop_assert_eq!(lines(&text).matches('\n').count(), text.matches('\n').count());

        let safe = String::from_iter(chars.iter().filter(|char| **char == '\n' || is_safe(char)));
        prop_assert_eq!(lines(&safe), safe.clone());
        prop_assert_eq!(one_line(&safe), safe.trim_end().replace('\n', " "));
    }
}
