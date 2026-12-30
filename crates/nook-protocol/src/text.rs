//! Cleaning text that nook did not write.
//!
//! The adapters of the agents need it too, and they do not know this crate.

pub use nook_agent::text::*;

/// `text` on one line, safe to print in a terminal.
#[must_use]
pub fn one_line(text: &str) -> String {
    escape(text.trim_end(), " ")
}

/// `text` with its line breaks, safe to print in a terminal.
#[must_use]
pub fn lines(text: &str) -> String {
    escape(text, "\n")
}

/// Escapes what could change what a terminal shows of the text around it.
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

/// Whether Unicode says that `char` is shown as nothing (`Default_Ignorable_Code_Point`), or
/// whether it is an empty Braille pattern or marks an annotation.
#[must_use]
pub fn is_invisible(char: char) -> bool {
    matches!(
        char,
        '\u{ad}'
            | '\u{34f}'
            | '\u{61c}'
            | '\u{115f}'..='\u{1160}'
            | '\u{17b4}'..='\u{17b5}'
            | '\u{180b}'..='\u{180f}'
            | '\u{200b}'..='\u{200f}'
            | '\u{202a}'..='\u{202e}'
            | '\u{2060}'..='\u{206f}'
            | '\u{2800}'
            | '\u{3164}'
            | '\u{fe00}'..='\u{fe0f}'
            | '\u{feff}'
            | '\u{ffa0}'
            | '\u{fff0}'..='\u{fffb}'
            | '\u{1bca0}'..='\u{1bca3}'
            | '\u{1d173}'..='\u{1d17a}'
            | '\u{e0000}'..='\u{e0fff}'
    )
}

#[cfg(test)]
mod tests;
