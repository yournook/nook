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
