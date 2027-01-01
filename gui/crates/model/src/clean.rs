//! Text from an agent, Git, GitHub, or a log is not trusted. Everything that an app shows of it
//! goes through here, so that no character of it can hide or reorder what is around it.

pub use nook_client::text::{everything, lines, one_line};
use nook_protocol::text::is_invisible;
use nook_words::chosen;

const TAB: usize = 4;

/// For one line of code or of a log: tabs become spaces, and every other character that shows
/// nothing is escaped.
#[must_use]
pub fn code(line: &str) -> String {
    if line.bytes().all(|byte| matches!(byte, b' '..=b'~')) {
        return line.to_owned();
    }
    let mut shown = String::with_capacity(line.len());
    let mut column = 0;
    for char in line.chars() {
        if char == '\t' {
            let spaces = TAB - column % TAB;
            shown.extend(std::iter::repeat_n(' ', spaces));
            column += spaces;
        } else if char.is_control() || is_invisible(char) {
            shown.extend(char.escape_unicode());
            column += char.escape_unicode().count();
        } else {
            shown.push(char);
            column += 1;
        }
    }
    shown
}

/// The lines of a log, without the escape sequences that color them.
#[must_use]
pub fn log(bytes: &[u8]) -> Vec<String> {
    let text = String::from_utf8_lossy(bytes);
    let lines = text.lines().map(|line| {
        // A program that shows its progress writes over the same line.
        let last = line.trim_end_matches('\r').rsplit('\r').next();
        code(&without_escapes(last.unwrap_or_default()))
    });
    lines.collect()
}

fn without_escapes(line: &str) -> String {
    let mut rest = line.chars().peekable();
    let mut shown = String::with_capacity(line.len());
    while let Some(char) = rest.next() {
        if char != '\u{1b}' {
            shown.push(char);
            continue;
        }
        match rest.next() {
            Some('[') => while rest.next().is_some_and(|it| !('@'..='~').contains(&it)) {},
            // A link or a title ends with a bell or with `ESC \`.
            Some(']') => {
                while let Some(char) = rest.next() {
                    if char == '\u{7}' || char == '\u{1b}' && rest.next_if_eq(&'\\').is_some() {
                        break;
                    }
                }
            }
            _ => {}
        }
    }
    shown
}

/// With a capital letter. A text stays as it is if its first word is a name, which has a character
/// that no word has, as in `test:` or `config.toml`. The product is always `nook`.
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

#[cfg(test)]
mod tests {
    use super::{code, log, sentence};

    #[test]
    fn what_shows_nothing_is_escaped_in_code() {
        assert_eq!(code("a\tb\t\tc"), "a   b       c");
        assert_eq!(
            code("x\u{202e}y\u{200b}z\u{1b}"),
            "x\\u{202e}y\\u{200b}z\\u{1b}"
        );
        assert_eq!(code("日本語"), "日本語");
    }

    #[test]
    fn a_log_has_no_colors_and_only_the_last_progress() {
        let bytes =
            b"\x1b[31mred\x1b[0m\r\n10%\r20%\n\x1b]8;;http://x\x07link\x1b]8;;\x1b\\!\n\xff";
        assert_eq!(log(bytes), ["red", "20%", "link!", "\u{fffd}"]);
    }

    #[test]
    fn a_sentence_has_a_capital_letter_unless_a_name_is_first() {
        assert_eq!(sentence("a gate did not pass"), "A gate did not pass");
        assert_eq!(sentence("nook could not push it"), "nook could not push it");
        assert_eq!(sentence("test: failed"), "test: failed");
        assert_eq!(sentence("échouée"), "Échouée");
        assert_eq!(sentence("l’agent travaille"), "L’agent travaille");
    }
}
