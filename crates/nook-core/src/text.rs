//! Cleaning text that nook did not write.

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
/// on its line, only its start was dropped, so that no text is lost.
fn after_control_string(rest: &str) -> &str {
    let Some(at) = rest.find(['\u{7}', '\u{1b}', '\u{9c}', '\r', '\n']) else {
        return rest;
    };
    let end = &rest[at..];
    end.strip_prefix(['\u{7}', '\u{9c}'])
        .or_else(|| end.strip_prefix("\u{1b}\\"))
        .unwrap_or(rest)
}

#[cfg(test)]
mod tests {
    use super::plain;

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
            ("\u{1b}[検索", "検索"),
            (
                "👨\u{200d}👩\u{200d}👧 e\u{301}",
                "👨\u{200d}👩\u{200d}👧 e\u{301}",
            ),
        ] {
            assert_eq!(plain(raw), expected, "{raw:?}");
        }
    }
}
