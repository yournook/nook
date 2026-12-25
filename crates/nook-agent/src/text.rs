//! Cleaning text that nook did not write.

/// The most characters of a [`short_line`].
const SHORT: usize = 200;

/// `raw` without what could control a terminal, for text that is pasted or comes from
/// GitHub. Whole escape sequences go, such as the colors of a copied log, and so do the
/// other control characters. Line breaks of every kind become `\n`, because many
/// terminals paste them as `\r`. Tabs stay.
#[must_use]
pub fn plain(raw: &str) -> String {
    let mut plain = String::with_capacity(raw.len());
    let mut rest = raw.chars();
    while let Some(char) = rest.next() {
        match char {
            '\r' => {
                let after = rest.as_str();
                rest = after.strip_prefix('\n').unwrap_or(after).chars();
                plain.push('\n');
            }
            '\u{2028}' | '\u{2029}' => plain.push('\n'),
            '\n' | '\t' => plain.push(char),
            '\u{1b}' => rest = after_escape(rest.as_str()).chars(),
            '\u{9b}' => rest = after_control_sequence(rest.as_str()).chars(),
            '\u{90}' | '\u{98}' | '\u{9d}'..='\u{9f}' => {
                rest = after_control_string(rest.as_str()).chars();
            }
            char if char.is_control() => {}
            char => plain.push(char),
        }
    }
    plain
}

/// `raw` as [`plain`] gives it, on one line.
#[must_use]
pub fn plain_line(raw: &str) -> String {
    plain(raw).replace(['\n', '\t'], " ")
}

/// `raw` as [`plain`] gives it, on one line, with one space between two words, and not too
/// long.
#[must_use]
pub fn short_line(raw: &str) -> String {
    let text = plain(raw);
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    line.chars().take(SHORT).collect()
}

/// Cuts off what `text` has after `most` characters, and puts `…` there.
pub fn cut(text: &mut String, most: usize) {
    if let Some((end, _)) = text.char_indices().nth(most) {
        text.truncate(end);
        text.push('…');
    }
}

/// The end of `text` of at most `limit` bytes, and whether it has more before that.
#[must_use]
pub fn last_bytes(text: &str, limit: usize) -> (&str, bool) {
    let mut from = text.len().saturating_sub(limit);
    while !text.is_char_boundary(from) {
        from += 1;
    }
    (&text[from..], from > 0)
}

/// `text` as one word of a shell.
pub(crate) fn shell_word(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}

/// What follows the escape sequence whose escape character came before `rest`.
fn after_escape(rest: &str) -> &str {
    if let Some(rest) = rest.strip_prefix('[') {
        return after_control_sequence(rest);
    }
    if let Some(rest) = rest.strip_prefix([']', 'P', 'X', '^', '_']) {
        return after_control_string(rest);
    }
    let end = rest.trim_start_matches(|char| matches!(char, ' '..='/'));
    end.strip_prefix(|char| matches!(char, '0'..='~'))
        .unwrap_or(rest)
}

/// What follows the parameters and the final character of a control sequence.
/// If it has no end, only its start was dropped.
fn after_control_sequence(rest: &str) -> &str {
    rest.trim_start_matches(|char| matches!(char, ' '..='?'))
        .strip_prefix(|char| matches!(char, '@'..='~'))
        .unwrap_or(rest)
}

/// What follows a string for the terminal, such as a title. If it has no end
/// on its line, only its start was dropped, so that no text is lost. It ends at the latest
/// where the next one can start. Otherwise, a long line of starts without an end would be
/// searched to its end for each of them.
fn after_control_string(rest: &str) -> &str {
    let ends = |char| matches!(char, '\u{7}' | '\u{1b}' | '\r' | '\n' | '\u{80}'..='\u{9f}');
    let Some(at) = rest.find(ends) else {
        return rest;
    };
    let end = &rest[at..];
    end.strip_prefix(['\u{7}', '\u{9c}'])
        .or_else(|| end.strip_prefix("\u{1b}\\"))
        .unwrap_or(rest)
}

#[cfg(test)]
mod tests {
    use super::{cut, last_bytes, plain, plain_line, short_line};

    #[test]
    fn the_end_of_a_text_starts_with_a_whole_character() {
        assert_eq!(last_bytes("aéb", 4), ("aéb", false));
        assert_eq!(last_bytes("aéb", 3), ("éb", true));
        assert_eq!(last_bytes("aéb", 2), ("b", true));
        assert_eq!(last_bytes("aéb", 0), ("", true));
    }

    #[test]
    fn only_what_a_text_has_after_the_most_characters_is_cut_off() {
        let mut text = "ééé".to_owned();
        cut(&mut text, 3);
        assert_eq!(text, "ééé");
        text.push_str("xy");
        cut(&mut text, 3);
        assert_eq!(text, "ééé…");
    }

    #[test]
    fn escape_sequences_and_control_characters_are_removed_and_line_breaks_kept() {
        for (raw, expected) in [
            ("\u{1b}[1;31merror\u{1b}[0m: no", "error: no"),
            ("\u{9b}31mred", "red"),
            ("\u{1b}]0;title\u{7}text", "text"),
            ("\u{1b}]8;;https://a.example\u{1b}\\link", "link"),
            ("\u{1b}Pdevice\u{9c}text", "text"),
            ("\u{1b}(Btext\u{1b}", "text"),
            ("a\u{0}b\u{7}c\u{7f}d\u{85}e", "abcde"),
            (
                "one\rtwo\r\nthree\nfour\u{2028}five",
                "one\ntwo\nthree\nfour\nfive",
            ),
            ("\tindented", "\tindented"),
            // What has no end takes no text with it.
            ("\u{1b}]no end", "no end"),
            ("\u{1b}]no end\nkept \u{7}too", "no end\nkept too"),
            // Nor does it reach into the next one, so that many of them take no longer.
            ("\u{9d}no end\u{9d}title\u{9c} text", "no end text"),
            ("\u{1b}[検索", "検索"),
            (
                "👨\u{200d}👩\u{200d}👧 e\u{301}",
                "👨\u{200d}👩\u{200d}👧 e\u{301}",
            ),
        ] {
            assert_eq!(plain(raw), expected, "{raw:?}");
        }
    }

    #[test]
    fn a_short_line_has_single_spaces_and_at_most_200_characters() {
        let raw = " a\n\n\u{1b}[31mb\t c ";
        assert_eq!(short_line(raw), "a b c");
        assert_eq!(plain_line(raw), " a  b  c ");
        assert_eq!(short_line(&"あ".repeat(201)), "あ".repeat(200));
    }
}
