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
