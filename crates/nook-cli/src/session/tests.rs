use std::time::Duration;

use nook_core::run::terminal::TerminalSize;

use super::{Below, Keys, REDRAW, Typed, View, blank, is_to_draw, text_of};

fn size(rows: u16, cols: u16) -> TerminalSize {
    TerminalSize {
        rows: rows.try_into().unwrap(),
        cols: cols.try_into().unwrap(),
    }
}

#[test]
fn a_session_is_drawn_once_nothing_more_has_arrived_or_the_last_time_is_long_ago() {
    assert!(is_to_draw(false, Duration::ZERO));
    assert!(!is_to_draw(true, Duration::ZERO));
    assert!(is_to_draw(true, REDRAW));
}

#[test]
fn only_what_changed_is_drawn_until_the_size_of_the_terminal_or_the_window_does() {
    const CLEAR: &str = "\x1b[2J";
    let window = size(10, 40);
    let mut view = View::new(size(3, 20), Below(None));
    view.parser.process(b"first\r\nsecond");
    let drawn = view.changes(window);
    assert!(drawn.contains(CLEAR), "{drawn:?}");
    assert!(
        drawn.contains("first") && drawn.contains("second"),
        "{drawn:?}"
    );

    view.parser.process(b"\r\nthird");
    let drawn = view.changes(window);
    assert!(
        !drawn.contains(CLEAR) && !drawn.contains("first"),
        "{drawn:?}"
    );
    assert!(drawn.contains("third"), "{drawn:?}");

    // The window shows as much as before, but nobody knows what it did with that.
    let drawn = view.changes(size(11, 40));
    assert!(
        drawn.contains(CLEAR) && drawn.contains("first"),
        "{drawn:?}"
    );

    view.parser.screen_mut().set_size(window.rows, window.cols);
    let drawn = view.changes(size(11, 40));
    assert!(
        drawn.contains(CLEAR) && drawn.contains("first"),
        "{drawn:?}"
    );
}

#[test]
fn what_is_said_below_has_the_last_row_and_as_much_of_it_as_fits() {
    let below = Below(Some("the agent works here"));
    let shown = |window: TerminalSize| {
        let room = below.room_in(window);
        let mut view = View::new(room, below);
        for row in 0..room.rows.get() {
            view.parser
                .process(format!("\x1b[{};1Hr{row}", row + 1).as_bytes());
        }
        let mut of_person = blank(window.rows, window.cols);
        of_person.process(view.changes(window).as_bytes());
        let screen = of_person.screen();
        let rows = screen.rows(0, window.cols.get());
        (rows.collect::<Vec<_>>(), screen.cursor_position())
    };
    let (rows, cursor) = shown(size(3, 30));
    assert_eq!(rows, ["r0", "r1", "the agent works here"]);
    assert_eq!(cursor, (1, 2));
    assert_eq!(shown(size(2, 9)).0, ["r0", "the agent"]);
    assert_eq!(shown(size(1, 30)).0, ["r0"]);
    assert_eq!(Below(None).room_in(size(3, 30)), size(3, 30));
}

#[test]
fn the_cursor_is_shown_unless_the_agent_hides_it() {
    const SHOW: &str = "\x1b[?25h";
    let mut view = View::new(TerminalSize::DEFAULT, Below(None));
    assert!(view.changes(TerminalSize::DEFAULT).ends_with(SHOW));
    view.parser.process(b"\x1b[?25l");
    assert!(!view.changes(TerminalSize::DEFAULT).contains(SHOW));
}

#[test]
fn the_terminal_of_the_agent_has_the_size_that_it_was_given() {
    let size = size(3, 4);
    let parser = blank(size.rows, size.cols);
    assert_eq!(parser.screen().size(), (size.rows, size.cols));
}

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
