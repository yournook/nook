use nook_core::run::terminal::TerminalSize;

use super::{Keys, Typed, blank, text_of};

#[test]
fn the_text_of_a_screen_has_its_rows_without_colors_and_empty_ones_below() {
    let size = TerminalSize::DEFAULT;
    let mut parser = blank(size.rows, size.cols);
    assert_eq!(text_of(parser.screen()), "");
    parser.process(b"\x1b[31mnot valid\x1b[m\r\n\r\ncode > ");
    let text = text_of(parser.screen());
    assert_eq!(text.replace(" \r", "\r"), "not valid\r\n\r\ncode >\r\n");
}

fn typed(for_agent: &[u8], leaves: bool) -> Typed {
    Typed {
        for_agent: for_agent.to_vec(),
        leaves,
    }
}

#[test]
fn only_the_prefix_and_what_follows_it_is_kept_from_the_agent() {
    let take = |bytes: &[u8]| Keys::default().take(bytes);

    assert_eq!(take(b"\x03\x1bq\xff\r"), typed(b"\x03\x1bq\xff\r", false));
    assert_eq!(take(b"a\x07\x07b"), typed(b"a\x07b", false));
    assert_eq!(take(b"a\x07xq"), typed(b"axq", false));
    assert_eq!(take(b"a\x07qb"), typed(b"a", true));
}

#[test]
fn the_prefix_works_in_a_read_of_its_own() {
    let mut keys = Keys::default();

    assert_eq!(keys.take(b"\x07"), typed(b"", false));
    assert_eq!(keys.take(b"q"), typed(b"", true));
}
