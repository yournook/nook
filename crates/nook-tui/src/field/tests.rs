use std::process::Command;
use std::time::Duration;

use nook_test_support::{Terminal, TerminalOptions};
use proptest::prelude::*;
use ratatui::buffer::Buffer;
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEvent, KeyModifiers};
use ratatui::layout::Rect;
use ratatui::style::Style;
use unicode_segmentation::UnicodeSegmentation;

use super::{Field, Typed};
use crate::canvas::Canvas;
use crate::fixtures::{LANGUAGES, text};
use crate::terminal::with_terminal;
use crate::theme::{Depth, Scheme, Theme};

const LONG: Duration = Duration::from_secs(60);

fn lines(text: &str) -> Field {
    let mut field = Field::lines();
    field.insert(text);
    field
}

fn press(field: &mut Field, code: KeyCode, modifiers: KeyModifiers) {
    assert_eq!(field.key(KeyEvent::new(code, modifiers)), Typed::Editing);
}

fn plain(field: &mut Field, code: KeyCode) {
    press(field, code, KeyModifiers::NONE);
}

/// Draws the field, and returns the screen and where the cursor is.
fn draw(field: &mut Field, width: u16, height: u16) -> (String, Option<(u16, u16)>) {
    let area = Rect::new(0, 0, width, height);
    let mut buffer = Buffer::empty(area);
    let cursor = field.draw(
        &mut Canvas::new(&mut buffer),
        area,
        &Theme::new(Scheme::Plain, Depth::Exact),
    );
    (text(&buffer), cursor)
}

/// What is before the cursor and after it, which typing a mark shows.
fn around(field: &Field) -> (String, String) {
    let mut marked = field.clone();
    marked.insert("|");
    let (before, after) = marked.text().split_once('|').unwrap();
    (before.to_owned(), after.to_owned())
}

#[test]
fn every_step_through_a_text_is_one_cluster() {
    for (language, text) in LANGUAGES {
        let clusters: Vec<&str> = text.graphemes(true).collect();
        let mut field = lines(text);
        for at in (0..clusters.len()).rev() {
            plain(&mut field, KeyCode::Left);
            let expected = (clusters[..at].concat(), clusters[at..].concat());
            assert_eq!(around(&field), expected, "{language}");
        }
        plain(&mut field, KeyCode::Left);
        for at in 1..=clusters.len() {
            plain(&mut field, KeyCode::Right);
            let expected = (clusters[..at].concat(), clusters[at..].concat());
            assert_eq!(around(&field), expected, "{language}");
        }
    }
}

#[test]
fn every_deletion_is_one_cluster() {
    for (language, text) in LANGUAGES {
        let clusters: Vec<&str> = text.graphemes(true).collect();
        let mut backwards = lines(text);
        let mut forwards = lines(text);
        plain(&mut forwards, KeyCode::Home);
        for left in (0..clusters.len()).rev() {
            plain(&mut backwards, KeyCode::Backspace);
            assert_eq!(backwards.text(), clusters[..left].concat(), "{language}");
            plain(&mut forwards, KeyCode::Delete);
            let rest = clusters[clusters.len() - left..].concat();
            assert_eq!(forwards.text(), rest, "{language}");
        }
        plain(&mut backwards, KeyCode::Backspace);
        plain(&mut forwards, KeyCode::Delete);
        assert_eq!((backwards.text(), forwards.text()), ("", ""));
    }
}

#[test]
fn a_word_is_what_unicode_takes_for_one_also_without_spaces() {
    for (text, left) in [
        ("fix the login", "fix the "),
        ("fix the login  ", "fix the "),
        ("검색 결과를", "검색 "),
        ("検索とカタカナ", "検索と"),
        ("並べ替え", "並べ替"),
        ("按时间", "按时"),
        ("ไว้ก่อน", "ไว้ก่อ"),
        ("खोज के परिणामों", "खोज के "),
        ("the 👨\u{200d}👩\u{200d}👧", "the "),
        ("word", ""),
        ("", ""),
    ] {
        for (code, modifiers) in [
            (KeyCode::Char('w'), KeyModifiers::CONTROL),
            (KeyCode::Backspace, KeyModifiers::ALT),
            (KeyCode::Backspace, KeyModifiers::CONTROL),
        ] {
            let mut field = lines(text);
            press(&mut field, code, modifiers);
            assert_eq!(field.text(), left, "{text:?}");
        }
        let mut field = lines(text);
        press(&mut field, KeyCode::Left, KeyModifiers::ALT);
        assert_eq!(around(&field).0, left, "{text:?}");
    }

    let mut field = lines("fix the login");
    plain(&mut field, KeyCode::Home);
    press(&mut field, KeyCode::Right, KeyModifiers::CONTROL);
    press(&mut field, KeyCode::Char('f'), KeyModifiers::ALT);
    assert_eq!(around(&field).0, "fix the");
    press(&mut field, KeyCode::Char('b'), KeyModifiers::ALT);
    assert_eq!(around(&field).0, "fix ");
}

#[test]
fn an_edit_that_joins_clusters_puts_the_cursor_after_them() {
    // Two halves of a flag, with a letter between them.
    let mut field = lines("🇯x🇵");
    plain(&mut field, KeyCode::Left);
    plain(&mut field, KeyCode::Backspace);
    assert_eq!(around(&field), ("🇯🇵".to_owned(), String::new()));

    let mut field = lines("👨👩");
    plain(&mut field, KeyCode::Left);
    plain(&mut field, KeyCode::Char('\u{200d}'));
    assert_eq!(draw(&mut field, 10, 1).1, Some((2, 0)));
    plain(&mut field, KeyCode::Backspace);
    assert_eq!(field.text(), "👩", "what follows was not typed now");
}

#[test]
fn text_that_comes_one_code_point_at_a_time_stays_together_anywhere_in_a_text() {
    let typed = LANGUAGES
        .iter()
        .map(|(_, text)| *text)
        .chain(["क्य", "🇫🇷", "❤\u{fe0f}\u{200d}🔥"]);
    for typed in typed {
        for existing in [
            "षा नमस्ते",
            "🇯🇵🇰🇷",
            "👍👩\u{200d}👧",
            "ที่นี่",
            "각각",
            "e\u{301}",
        ] {
            let clusters: Vec<&str> = existing.graphemes(true).collect();
            for at in 0..=clusters.len() {
                let mut field = lines(existing);
                plain(&mut field, KeyCode::Home);
                for _ in 0..at {
                    plain(&mut field, KeyCode::Right);
                }
                for char in typed.chars() {
                    plain(&mut field, KeyCode::Char(char));
                }
                let expected = [&clusters[..at].concat(), typed, &clusters[at..].concat()];
                assert_eq!(field.text(), expected.concat(), "{typed} at {at}");
            }
        }
    }
}

#[test]
fn the_keys_of_a_line_stay_in_the_line() {
    let mut field = lines("one\ntwo three\nfour");
    plain(&mut field, KeyCode::Up);
    press(&mut field, KeyCode::Char('a'), KeyModifiers::CONTROL);
    assert_eq!(around(&field).0, "one\n");
    press(&mut field, KeyCode::Char('e'), KeyModifiers::CONTROL);
    assert_eq!(around(&field).0, "one\ntwo three");
    press(&mut field, KeyCode::Char('u'), KeyModifiers::CONTROL);
    assert_eq!(field.text(), "one\n\nfour");
}

#[test]
fn up_and_down_go_by_the_rows_that_are_shown() {
    // Rows of 6 columns, and one for the cursor.
    let mut field = lines("検索結果を\nab");
    let (screen, cursor) = draw(&mut field, 7, 3);
    assert_eq!(screen, "検索結\n果を\nab");
    assert_eq!(cursor, Some((2, 2)));

    plain(&mut field, KeyCode::Up);
    assert_eq!(draw(&mut field, 7, 3).1, Some((2, 1)));
    plain(&mut field, KeyCode::End);
    plain(&mut field, KeyCode::Up);
    assert_eq!(draw(&mut field, 7, 3).1, Some((4, 0)));
    plain(&mut field, KeyCode::Up);
    assert_eq!(draw(&mut field, 7, 3).1, Some((4, 0)), "the top stops");
    plain(&mut field, KeyCode::Down);
    plain(&mut field, KeyCode::Down);
    assert_eq!(draw(&mut field, 7, 3).1, Some((2, 2)), "a shorter row");
    plain(&mut field, KeyCode::Down);
    assert_eq!(draw(&mut field, 7, 3).1, Some((2, 2)), "the end stops");
}

#[test]
fn the_arrows_and_the_deletions_go_over_a_break_between_words() {
    let shown = "fix the\nlogin\nnow";
    let mut field = lines("fix the login now");
    // Rows of 8 columns.
    assert_eq!(draw(&mut field, 9, 3), (shown.to_owned(), Some((3, 2))));
    for expected in [(2, 2), (1, 2), (0, 2), (5, 1), (4, 1)] {
        plain(&mut field, KeyCode::Left);
        assert_eq!(draw(&mut field, 9, 3).1, Some(expected));
    }
    for expected in [(5, 1), (0, 2)] {
        plain(&mut field, KeyCode::Right);
        assert_eq!(draw(&mut field, 9, 3).1, Some(expected));
    }
    assert_eq!(around(&field).1, "now");
    assert_eq!(field.text(), "fix the login now", "it has no breaks");

    // Without the space, it is one word, which fills a row.
    let mut joined = field.clone();
    plain(&mut joined, KeyCode::Backspace);
    assert_eq!(joined.text(), "fix the loginnow");
    let expected = ("fix the\nloginnow\n".to_owned(), Some((5, 1)));
    assert_eq!(draw(&mut joined, 9, 3), expected);

    plain(&mut field, KeyCode::Left);
    plain(&mut field, KeyCode::Delete);
    assert_eq!(field, joined);
    plain(&mut field, KeyCode::Delete);
    assert_eq!(field.text(), "fix the loginow");
}

#[test]
fn the_next_character_goes_into_the_cell_of_the_cursor() {
    // Rows of 4 columns. The cursor is at the mark.
    for (text, next, cell) in [
        ("abc|", 'x', (3, 0)),
        ("abcd|", 'x', (0, 1)),
        ("abcd|", '検', (0, 1)),
        ("検索|", '結', (0, 1)),
        ("abcdef|", 'x', (2, 1)),
        ("ab |", 'x', (3, 0)),
        ("abc |", 'x', (0, 1)),
        ("abcd |", 'x', (0, 1)),
        ("abcd  |", 'x', (0, 1)),
        ("a\t|", 'x', (0, 1)),
        // Before what is on the next row already, and before a space that hangs.
        ("abcd |ef", 'x', (0, 1)),
        ("abcd | ef", 'x', (0, 1)),
        ("abcd| ef", 'x', (0, 1)),
        ("検索|結果", '順', (0, 1)),
        // At the end of a full row, with another line below.
        ("abcd|\nef", 'x', (0, 1)),
        ("abcd |\nef", 'x', (0, 1)),
        ("ab\nabcd|", 'x', (0, 2)),
        ("\n|\nab", 'x', (0, 1)),
    ] {
        let (before, after) = text.split_once('|').unwrap();
        let mut field = lines(&[before, after].concat());
        for _ in after.graphemes(true) {
            plain(&mut field, KeyCode::Left);
        }
        assert_eq!(draw(&mut field, 5, 9).1, Some(cell), "{text:?}");

        plain(&mut field, KeyCode::Char(next));
        let (screen, _) = draw(&mut field, 5, 9);
        let row = screen.lines().nth(usize::from(cell.1)).unwrap();
        // No character before the cell is wide.
        let there = row.chars().nth(usize::from(cell.0));
        assert_eq!(there, Some(next), "{text:?}: {screen}");
    }
}

#[test]
fn the_empty_row_after_a_full_one_is_there_only_for_the_cursor() {
    let mut field = lines("abcd\nef");
    assert_eq!(draw(&mut field, 5, 3).0, "abcd\nef\n");
    assert_eq!(field.height(5), 2);
    plain(&mut field, KeyCode::Home);
    plain(&mut field, KeyCode::Left);
    let expected = ("abcd\n\nef".to_owned(), Some((0, 1)));
    assert_eq!(draw(&mut field, 5, 3), expected);
    assert_eq!(field.height(5), 3);
    assert_eq!(field.height(6), 2);

    let mut up = field.clone();
    plain(&mut up, KeyCode::Up);
    let expected = ("abcd\nef\n".to_owned(), Some((0, 0)));
    assert_eq!(draw(&mut up, 5, 3), expected);
    plain(&mut field, KeyCode::Down);
    let expected = ("abcd\nef\n".to_owned(), Some((0, 1)));
    assert_eq!(draw(&mut field, 5, 3), expected);
    assert_eq!(around(&field).1, "ef");

    // The narrowest area has a column for the text.
    let mut field = lines("ab");
    assert_eq!(draw(&mut field, 1, 3), ("a\nb\n".to_owned(), Some((0, 2))));
    assert_eq!(field.height(0), 3);
}

#[test]
fn up_and_down_go_over_a_break_between_words() {
    // Rows of 6 columns: `ab`, `cdefg`, and `h`.
    let mut field = lines("ab cdefg h");
    plain(&mut field, KeyCode::Left);
    plain(&mut field, KeyCode::Left);
    assert_eq!(draw(&mut field, 7, 3).1, Some((5, 1)));
    plain(&mut field, KeyCode::Up);
    // Behind the space, it would be in the row that it came from.
    assert_eq!(draw(&mut field, 7, 3).1, Some((2, 0)));
    plain(&mut field, KeyCode::Down);
    assert_eq!(draw(&mut field, 7, 3).1, Some((2, 1)));
    plain(&mut field, KeyCode::Down);
    assert_eq!(draw(&mut field, 7, 3).1, Some((1, 2)));

    // Between two spaces that hang, it is in the row below them.
    let mut field = lines("abcd  ef");
    for _ in 0..3 {
        plain(&mut field, KeyCode::Left);
    }
    assert_eq!(draw(&mut field, 5, 3).1, Some((0, 1)));
    plain(&mut field, KeyCode::Down);
    assert_eq!(draw(&mut field, 5, 3).1, Some((0, 1)));
    plain(&mut field, KeyCode::Up);
    assert_eq!(draw(&mut field, 5, 3).1, Some((0, 0)));
}

#[test]
fn a_tab_that_does_not_fit_hangs_after_its_row() {
    let mut field = lines("abc\tde");
    // Rows of 5 columns, and then the 9 that it takes.
    assert_eq!(draw(&mut field, 6, 2), ("abc\nde".to_owned(), Some((2, 1))));
    assert_eq!(draw(&mut field, 10, 2).0, "abc    de\n");
}

#[test]
fn a_text_that_is_higher_than_the_field_scrolls_with_the_cursor() {
    let mut field = lines("1\n2\n3\n4\n5");
    assert!(draw(&mut field, 40, 3).0.starts_with("3\n4\n5"));
    for _ in 0..3 {
        plain(&mut field, KeyCode::Up);
    }
    let (screen, cursor) = draw(&mut field, 40, 3);
    assert!(screen.starts_with("2\n3\n4"), "{screen}");
    assert_eq!(cursor, Some((1, 0)));
}

#[test]
fn a_field_of_one_line_shows_the_part_with_the_cursor_and_counts_spaces() {
    let mut field = Field::line();
    field.insert("ab ");
    assert_eq!(draw(&mut field, 7, 1), ("ab".to_owned(), Some((3, 0))));

    field.insert("cdefgh");
    // It has no row below, so the last column is for the cursor.
    assert_eq!(draw(&mut field, 7, 1), ("cdefgh".to_owned(), Some((6, 0))));
    plain(&mut field, KeyCode::Char('i'));
    assert_eq!(draw(&mut field, 7, 1), ("i".to_owned(), Some((1, 0))));
    plain(&mut field, KeyCode::Home);
    assert_eq!(draw(&mut field, 7, 1), ("ab".to_owned(), Some((0, 0))));
}

#[test]
fn characters_that_change_the_direction_are_kept_and_made_visible() {
    let mut field = lines("a\u{202e}b");
    assert_eq!(field.text(), "a\u{202e}b");
    let (screen, cursor) = draw(&mut field, 40, 2);
    assert!(screen.starts_with("a\\u{202e}b\n"), "{screen}");
    assert_eq!(cursor, Some((10, 0)));
}

#[test]
fn a_shortcut_that_the_field_does_not_know_types_nothing() {
    let mut field = lines("");
    for modifiers in [
        KeyModifiers::CONTROL,
        KeyModifiers::ALT,
        KeyModifiers::SUPER,
    ] {
        press(&mut field, KeyCode::Char('x'), modifiers);
    }
    press(&mut field, KeyCode::Char('X'), KeyModifiers::SHIFT);
    assert_eq!(field.text(), "X");
}

/// Set in the environment of the child of the test below.
const CHILD: &str = "NOOK_TUI_FIELD_CHILD";

/// Shows a field on the terminal until it sends, and prints what it sent.
#[test]
fn child_sends_a_field() {
    if std::env::var_os(CHILD).is_none() {
        return;
    }
    let sent = with_terminal(|terminal, keyboard| {
        let mut field = Field::lines();
        loop {
            terminal.draw(|frame| {
                let mut area = frame.area();
                area.height -= 1;
                let theme = Theme::new(Scheme::Plain, Depth::Exact);
                let mut canvas = Canvas::new(frame.buffer_mut());
                canvas.put(0, area.height, keyboard.new_line(), Style::new());
                let cursor = field.draw(&mut canvas, area, &theme);
                frame.set_cursor_position(cursor.unwrap());
            })?;
            match event::read()? {
                Event::Key(key) => {
                    if field.key(key) == Typed::Send {
                        return Ok(field.text().to_owned());
                    }
                }
                Event::Paste(text) => field.insert(&text),
                _ => {}
            }
        }
    });
    println!("sent {:?}", sent.unwrap());
}

#[test]
fn the_keys_for_a_new_line_and_pasted_line_breaks_do_not_send_and_enter_does() {
    for (exact_keys, hint, keys) in [
        (false, "ctrl+j", &["\x1b\r", "\n"][..]),
        (
            true,
            "shift+enter",
            &["\x1b[13;2u", "\x1b[13;3u", "\x1b[106;5u"],
        ),
    ] {
        let mut command = Command::new(std::env::current_exe().unwrap());
        command
            .args(["--exact", "field::tests::child_sends_a_field"])
            .args(["--nocapture", "--test-threads=1"])
            .env(CHILD, "1");
        let options = TerminalOptions::default()
            .size(24, 200)
            .exact_keys(exact_keys);
        let mut terminal = Terminal::spawn(command, &options);
        terminal.wait_for_text(LONG, hint);

        let mut expected = String::new();
        for (key, number) in keys.iter().zip(1..) {
            terminal.send(format!("{number}検{key}").as_bytes());
            expected.extend([number.to_string().as_str(), "検\n"]);
        }
        terminal.send("\x1b[200~\x1b[31mpa\x1b]0;title\x07sted\x1b[0m\rend\r\x1b[201~".as_bytes());
        expected.push_str("pasted\nend\n");
        terminal.send(b"last");
        expected.push_str("last");
        // The field is still open, with every line on a row of its own.
        terminal.wait_for(LONG, |screen| {
            let rows: Vec<String> = screen.rows(0, 200).collect();
            let shown: Vec<&str> = expected.lines().collect();
            (screen.alternate_screen()
                && rows
                    .iter()
                    .zip(&shown)
                    .all(|(row, line)| row.trim_end() == *line))
            .then_some(())
        });

        terminal.send(b"\r");
        terminal.wait_for_exit(LONG);
        let screen = terminal.screen_text();
        assert!(screen.contains(&format!("sent {expected:?}")), "{screen}");
    }
}

/// Keys that edit, and text that joins and splits clusters.
fn edits() -> impl Strategy<Value = Vec<(KeyCode, KeyModifiers, String)>> {
    let code = prop_oneof![
        Just(KeyCode::Left),
        Just(KeyCode::Right),
        Just(KeyCode::Up),
        Just(KeyCode::Down),
        Just(KeyCode::Home),
        Just(KeyCode::End),
        Just(KeyCode::Backspace),
        Just(KeyCode::Delete),
        prop::sample::select(vec!['j', 'w', 'u', 'a', 'e', 'b', 'f', 'h']).prop_map(KeyCode::Char),
        any::<char>().prop_map(KeyCode::Char),
    ];
    let modifiers = prop::sample::select(vec![
        KeyModifiers::NONE,
        KeyModifiers::CONTROL,
        KeyModifiers::ALT,
    ]);
    let pieces = [
        "\u{200d}",
        "👨",
        "👩",
        "🏽",
        "🇯",
        "🇵",
        "\u{301}",
        "\u{fe0f}",
        "e",
        " ",
        "\r",
        "\n",
        "\t",
        "ที่",
        "\u{e33}",
        "न",
        "\u{94d}",
        "द",
        "ी",
        "\u{1112}",
        "\u{1161}",
        "\u{11ab}",
        "検",
        "カ",
        "\u{3099}",
        "\u{1b}",
        "[",
        "\u{202e}",
        "ب",
    ];
    let pasted = prop_oneof![
        3 => prop::collection::vec(prop::sample::select(pieces.to_vec()), 0..6)
            .prop_map(|pieces| pieces.concat()),
        1 => any::<String>(),
    ];
    prop::collection::vec((code, modifiers, pasted), 0..40)
}

proptest! {
    #[test]
    fn the_cursor_is_always_between_clusters_whatever_is_typed(
        edits in edits(),
        one_line in any::<bool>(),
        width in 1_u16..20,
    ) {
        let mut field = if one_line {
            Field::line()
        } else {
            Field::lines()
        };
        for (code, modifiers, pasted) in edits {
            for paste in [false, true] {
                if paste {
                    field.insert(&pasted);
                } else {
                    field.key(KeyEvent::new(code, modifiers));
                }
                let cursor = field.cursor();
                let mut boundaries = field.text.grapheme_indices(true).map(|(index, _)| index);
                prop_assert!(
                    cursor == field.text.len() || boundaries.any(|at| at == cursor),
                    "{:?} at {}", field.text, cursor
                );
                let controls = field.text.chars().any(|char| {
                    char.is_control() && (one_line || !matches!(char, '\n' | '\t'))
                });
                prop_assert!(!controls, "{:?}", field.text);
                let (_, cursor) = draw(&mut field, width, 3);
                let (x, y) = cursor.unwrap();
                prop_assert!(x < width && y < 3);
            }
        }
    }
}
