use std::num::NonZeroU16;

use super::look::tests::LIGHT;
use super::*;

fn size(rows: u16, cols: u16) -> TerminalSize {
    let (rows, cols) = (NonZeroU16::new(rows), NonZeroU16::new(cols));
    TerminalSize {
        rows: rows.unwrap(),
        cols: cols.unwrap(),
    }
}

fn terminal(rows: u16, cols: u16, printed: &[u8]) -> Terminal {
    let mut terminal = Terminal::default();
    terminal.set_size(size(rows, cols));
    terminal.print(printed);
    terminal
}

fn everything(terminal: &mut Terminal) -> Vec<Row> {
    let rows = terminal.rows();
    rows.map(|row| terminal.row(row, &LIGHT).unwrap()).collect()
}

fn texts(terminal: &mut Terminal) -> Vec<String> {
    let lines = everything(terminal).into_iter().map(|row| {
        let texts: Vec<_> = row.into_iter().map(|run| run.text).collect();
        texts.join("|").trim_end().to_owned()
    });
    lines.collect()
}

const NONE: [usize; 0] = [];

const PRINTED: &str = "\x1b[1;31mred\x1b[0m plain \x1b[7m逆\x1b[0m\r\n日本語 and \u{1f469}\u{200d}\u{1f4bb}\r\n\
     \x1b[38;2;1;2;3;48;5;208mboth\x1b[0m\r\nfour\r\nfive\x1b[2;1Hover";

#[test]
fn the_same_bytes_give_the_same_rows_wherever_they_are_split() {
    let bytes = PRINTED.as_bytes();
    let whole = everything(&mut terminal(3, 20, bytes));
    assert!(!whole.iter().all(Vec::is_empty));
    for at in 0..bytes.len() {
        let mut split = terminal(3, 20, &bytes[..at]);
        split.print(&bytes[at..]);
        assert_eq!(everything(&mut split), whole, "{at}");
    }
}

#[test]
fn a_wide_character_has_two_columns_and_a_run_of_its_own() {
    let mut terminal = terminal(2, 20, "a日本b c".as_bytes());
    let row = terminal.row(0, &LIGHT).unwrap();
    let places: Vec<_> = { row.iter() }
        .map(|run| (run.column, run.columns, run.text.trim_end()))
        .collect();
    assert_eq!(
        places,
        [(0, 1, "a"), (1, 2, "日"), (3, 2, "本"), (5, 15, "b c")]
    );
}

#[test]
fn a_run_has_the_look_that_it_ends_up_with() {
    let printed = b"\x1b[1;31mred\x1b[0m \x1b[7mturned\x1b[0m\x1b[2;4mpale\x1b[0m";
    let mut terminal = terminal(2, 20, printed);
    let row = terminal.row(0, &LIGHT).unwrap();
    let looks: Vec<_> = row.iter().map(|run| (run.text.trim(), run.look)).collect();
    let [("red", red), ("turned", turned), ("pale", pale)] = looks[..] else {
        panic!("{looks:?}");
    };
    assert!(red.is_bold && red.ink == LIGHT.red && red.under.is_none());
    assert_eq!((turned.ink, turned.under), (LIGHT.ground, Some(LIGHT.body)));
    assert!(pale.is_dim && pale.is_underlined && !pale.is_bold);
}

#[test]
fn a_row_keeps_its_number_when_it_scrolls_out_and_when_the_oldest_are_gone() {
    let lines = |range: Range<usize>| {
        let lines: Vec<_> = range.map(|line| format!("line {line}\r\n")).collect();
        lines.concat()
    };
    let mut terminal = terminal(4, 20, lines(0..10).as_bytes());
    assert_eq!((terminal.rows(), terminal.top()), (0..11, 7));
    assert_eq!(texts(&mut terminal)[2], "line 2");
    assert_eq!(terminal.cursor().unwrap().at.row, 10);

    terminal.print(lines(10..SCROLLBACK + 20).as_bytes());
    let rows = terminal.rows();
    assert!(rows.start > 0 && rows.len() == SCROLLBACK + 4, "{rows:?}");
    let first = terminal.row(rows.start, &LIGHT).unwrap();
    assert_eq!(first[0].text.trim(), format!("line {}", rows.start));
    assert!(terminal.row(rows.start - 1, &LIGHT).is_none());
    assert!(terminal.row(rows.end, &LIGHT).is_none());
}

#[test]
fn a_new_size_in_the_middle_keeps_what_was_printed() {
    let mut terminal = terminal(4, 20, b"one\r\ntwo\r\nthree\r\nfour");
    terminal.set_size(size(2, 10));
    terminal.print(b"\r\nfive");
    assert_eq!(
        texts(&mut terminal),
        ["one", "two", "three", "four", "five"]
    );
    terminal.set_size(size(4, 30));
    terminal.print(b" and more");
    assert_eq!(terminal.size(), size(4, 30));
    let all = texts(&mut terminal);
    assert!(all.contains(&"three".to_owned()) && all.contains(&"five and more".to_owned()));
}

#[test]
fn only_the_rows_that_changed_are_news() {
    let mut terminal = terminal(4, 20, b"one\r\ntwo\r\nthree");
    let mut viewed = Viewed::default();
    let mut news = |terminal: &mut Terminal, range, colors: &Colors| {
        let news = viewed.news(terminal, range, colors);
        news.into_iter()
            .map(|(number, _)| number)
            .collect::<Vec<_>>()
    };
    assert_eq!(news(&mut terminal, 0..9, &LIGHT), [0, 1, 2, 3]);
    assert_eq!(news(&mut terminal, 0..9, &LIGHT), NONE);
    terminal.print(b"\x1b[2;1HTWO");
    assert_eq!(news(&mut terminal, 0..9, &LIGHT), [1]);
    // It forgot the others while it was scrolled away.
    assert_eq!(news(&mut terminal, 2..3, &LIGHT), NONE);
    assert_eq!(news(&mut terminal, 0..4, &LIGHT), [0, 1, 3]);
    let other = Colors {
        ground: Rgb(0),
        ..LIGHT
    };
    assert_eq!(news(&mut terminal, 0..4, &other), [0, 1, 2]);
}

#[test]
fn nothing_of_the_output_hides_or_turns_what_is_around_it() {
    let printed = "a\u{202e}b\u{200b}c \u{2764}\u{fe0f}";
    let shown = texts(&mut terminal(2, 20, printed.as_bytes()))[0].replace('|', "");
    assert_eq!(shown, "abc \u{2764}\u{fe0f}");
}

#[test]
fn a_selection_is_the_text_as_it_was_printed() {
    let mut terminal = terminal(
        3,
        10,
        "one\r\na line that is broken\r\n日本 x\r\n".as_bytes(),
    );
    let place = |row, column| Place { row, column };
    let all = terminal.text(place(0, 0), place(9, 0));
    assert_eq!(all.trim_end(), "one\na line that is broken\n日本 x");
    // The other way around, and not from the beginning of a row.
    assert_eq!(terminal.text(place(4, 4), place(4, 0)), "日本");
    assert_eq!(terminal.text(place(1, 2), place(2, 2)), "line that");
}

#[test]
fn a_word_ends_where_it_does_for_a_person() {
    let mut terminal = terminal(2, 20, "see src/a.rs 直す".as_bytes());
    let mut word = |column| {
        let (from, to) = terminal.word_at(Place { row: 0, column });
        terminal.text(from, to)
    };
    assert_eq!(word(1), "see");
    assert_eq!(word(3), "");
    assert_eq!(word(5), "src");
}
