use std::num::NonZeroU16;

use super::{Mirror, TerminalSize};

fn mirror(rows: u16, cols: u16) -> Mirror {
    Mirror::new(TerminalSize {
        rows: NonZeroU16::new(rows).unwrap(),
        cols: NonZeroU16::new(cols).unwrap(),
    })
}

/// The screen and everything above it, with its colors, its cursor, and its modes.
fn all_of(mirror: &Mirror) -> (String, Vec<String>) {
    let mut screen = mirror.parser.screen().clone();
    let state = screen.state_formatted();
    let (_, cols) = screen.size();
    let above = (1..=screen.scrollback_len()).rev().map(|above| {
        screen.set_scrollback(above);
        screen.rows(0, cols.get()).next().unwrap()
    });
    (state, above.collect())
}

/// Prints in two terminals, of which one has only what is drawn of the first.
fn assert_same_after(before: &str, later: &str) {
    let mut whole = mirror(6, 20);
    whole.print(before.as_bytes());
    let mut drawn = mirror(6, 20);
    drawn.print(whole.drawn().as_bytes());
    assert_eq!(all_of(&drawn), all_of(&whole), "{before:?}");
    for mirror in [&mut whole, &mut drawn] {
        mirror.print(later.as_bytes());
    }
    let (screen, above) = all_of(&drawn);
    let (wanted, wanted_above) = all_of(&whole);
    assert_eq!(screen, wanted, "{before:?} {later:?}");
    if !before.contains("\x1b[?1049h") {
        assert_eq!(above, wanted_above, "{before:?} {later:?}");
    }
}

#[test]
fn what_is_drawn_makes_the_same_screen_and_it_goes_on_the_same() {
    let lines: String = (0..20)
        .flat_map(|line| ["line ".to_owned(), line.to_string(), "\r\n".to_owned()])
        .collect();
    let colors = "\x1b[1;31mred\x1b[48;2;1;2;3m on blue \x1b[m日本語 e\u{301}";
    // An editor has rows that scroll on their own, and a screen that goes when it ends.
    let editor = "$ vi\r\n\x1b7\x1b[?1049h\x1b[2;4r\x1b[2Jtext\x1b[3;5H\x1b[7m";
    let at_the_end = "\x1b[3;1H01234567890123456789";
    let befores = [
        "",
        &lines,
        colors,
        editor,
        at_the_end,
        "\x1b[2;4r\x1b[?6h\x1b[2;3Hx",
        "\x1b[?25l\x1b[?2004h\x1b[?1h",
    ];
    let laters = [
        "",
        "more",
        "\r\n\r\n\r\n\r\nmore\r\n",
        "\x1b8back",
        "\x1b[?1049l$ ",
        "\x1b[Htop\x1bM\x1bM",
    ];
    for before in befores {
        for later in laters {
            assert_same_after(&format!("{lines}{before}"), later);
            assert_same_after(before, later);
        }
    }
}

#[test]
fn it_is_cut_only_where_no_character_and_no_sequence_is_open() {
    let mut mirror = mirror(6, 20);
    let output = "a日\x1b[1;31mb\x1b(B\x1b]0;title\x07c\x1bP1$r\x1b\\d\x1bMe";
    let places: String = { output.bytes() }
        .map(|byte| {
            mirror.print(&[byte]);
            if mirror.is_between() { '|' } else { '.' }
        })
        .collect();
    let expected = "|..|\
                    ......||\
                    ..|\
                    .........||\
                    ......||\
                    .||";
    assert_eq!(places, expected);
}

/// `fish` waits at its start until its terminal has said what it is.
#[test]
fn it_answers_what_a_program_asks_its_terminal() {
    let mut mirror = mirror(6, 20);
    assert_eq!(mirror.print(b"\x1b[c"), b"\x1b[?1;2c");
    assert_eq!(mirror.print(b"\x1b[3;5H\x1b[0c\x1b[6"), b"\x1b[?1;2c");
    assert_eq!(mirror.print(b"n"), b"\x1b[3;5R");
    assert_eq!(mirror.print(b"\x1b[5n"), b"\x1b[0n");
    assert_eq!(mirror.print(b"text\x1b[31m\x1b[?6n\x1b[>c"), b"");
}
