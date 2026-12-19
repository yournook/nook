//! Printing text that nook did not write.
//!
//! File names, branch names, and messages can come from an agent. A control
//! character in them could rewrite what the terminal shows, for example a Failed
//! as a Passed, so it is escaped. The same goes for the characters that change
//! the direction of the text after them.

/// `text` on one line.
#[must_use]
pub fn one_line(text: &str) -> String {
    escape(text.trim_end(), " ")
}

/// `text` with its line breaks.
#[must_use]
pub fn lines(text: &str) -> String {
    escape(text, "\n")
}

fn escape(text: &str, newline: &str) -> String {
    let mut escaped = String::new();
    for char in text.chars() {
        match char {
            '\n' => escaped.push_str(newline),
            char if char.is_control() || changes_direction(char) => {
                escaped.extend(char.escape_unicode());
            }
            char => escaped.push(char),
        }
    }
    escaped
}

fn changes_direction(char: char) -> bool {
    matches!(
        char,
        '\u{61c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'
    )
}

#[cfg(test)]
mod tests {
    use super::{lines, one_line};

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
}
