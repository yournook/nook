//! Writing the clipboard of the user.
//!
//! The terminal does it, so that it also works over SSH. `docs/platform-behavior.md` has
//! what each terminal does with an `OSC 52`. None of them answers, so nobody knows
//! whether the text arrived.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use nook_core::text::plain;
use vt100::{Callbacks, Screen};

/// What goes to the clipboard, until it is sent to the terminal.
#[derive(Debug, Default)]
pub(crate) struct Clipboard {
    /// Whether the user wants text to be copied.
    pub(crate) copies: bool,
    in_tmux: bool,
    waiting: Vec<u8>,
}

impl Clipboard {
    pub(crate) fn new(settings: nook_core::config::Clipboard, in_tmux: bool) -> Self {
        Self {
            copies: settings.copy,
            in_tmux,
            waiting: Vec::new(),
        }
    }

    /// Copies `text` without its control characters. Returns how many lines it has, or
    /// `None` if nothing is copied: a text without anything to see does not replace what
    /// is in the clipboard.
    pub(crate) fn copy(&mut self, text: &str) -> Option<usize> {
        let text = plain(text);
        if !self.copies || text.trim().is_empty() {
            return None;
        }
        let body = format!("52;c;{}", STANDARD.encode(&text));
        self.waiting.extend(osc(&body, self.in_tmux).into_bytes());
        Some(text.lines().count())
    }

    /// What has to be sent to the terminal now, if anything.
    pub(crate) fn take(&mut self) -> Option<Vec<u8>> {
        Some(std::mem::take(&mut self.waiting)).filter(|bytes| !bytes.is_empty())
    }
}

/// The sequence that gives the terminal the command `body`, which has no control
/// characters. tmux passes a sequence on to its terminal only in a wrapping of its own.
pub(crate) fn osc(body: &str, in_tmux: bool) -> String {
    if in_tmux {
        format!("\x1bPtmux;\x1b\x1b]{body}\x1b\x1b\\\x1b\\")
    } else {
        format!("\x1b]{body}\x1b\\")
    }
}

/// The text that an agent wrote to the clipboard of its terminal, until it is looked at.
/// A request to read the clipboard gets no answer.
#[derive(Debug, Default)]
pub(crate) struct FromAgent(Option<String>);

impl FromAgent {
    pub(crate) fn take(&mut self) -> Option<String> {
        self.0.take()
    }
}

impl Callbacks for FromAgent {
    /// Keeps the first text. `targets` can also name only another buffer than the
    /// clipboard.
    fn copy_to_clipboard(&mut self, _: &mut Screen, targets: &[u8], data: &[u8]) {
        if self.0.is_none()
            && (targets.is_empty() || targets.contains(&b'c'))
            && let Ok(bytes) = STANDARD.decode(data)
        {
            self.0 = String::from_utf8(bytes).ok();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Clipboard;

    /// What is sent for `text`.
    fn sent(text: &str, in_tmux: bool) -> Option<String> {
        let mut clipboard = Clipboard {
            copies: true,
            in_tmux,
            ..Clipboard::default()
        };
        clipboard.copy(text);
        let bytes = clipboard.take();
        assert_eq!(clipboard.take(), None, "it is sent once");
        bytes.map(|bytes| String::from_utf8(bytes).unwrap())
    }

    #[test]
    fn no_text_can_end_the_sequence_or_begin_another_one() {
        // "ab\nc" in Base64.
        let expected = "\x1b]52;c;YWIKYw==\x1b\\";
        assert_eq!(sent("ab\nc", false).as_deref(), Some(expected));
        let hostile = "a\x1b\\\x07\u{9c}b\r\n\x1b]0;title\x07c\x1b[2J";
        assert_eq!(sent(hostile, false).as_deref(), Some(expected));
        let wrapped = "\x1bPtmux;\x1b\x1b]52;c;YWIKYw==\x1b\x1b\\\x1b\\";
        assert_eq!(sent(hostile, true).as_deref(), Some(wrapped));
    }

    #[test]
    fn a_text_without_anything_to_see_leaves_the_clipboard_as_it_is() {
        for text in ["", "  \n\t ", "\x1b[31m\x1b[m"] {
            assert_eq!(sent(text, false), None, "{text:?}");
        }
    }
}
