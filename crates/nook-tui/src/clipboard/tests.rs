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
