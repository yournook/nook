use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use unicode_segmentation::UnicodeSegmentation;

use super::{Breaks, Doc, Kind, LineKind, MAX_LINE, Pager};
use crate::text::fold;

fn doc(bytes: &[u8]) -> Doc {
    let mut doc = Doc::new(Kind::Plain);
    doc.push(bytes);
    doc
}

fn view(pager: &mut Pager, columns: usize, rows: usize) -> Vec<String> {
    let rows = pager.view(columns, rows, None).into_iter();
    rows.map(|row| row.text).collect()
}

#[test]
fn bytes_in_pieces_have_the_same_lines_as_all_at_once() {
    let mut bytes = "a\n\n検索結果\nb\r\n\t\u{1b}[2Jc\n".as_bytes().to_vec();
    bytes.extend_from_slice(b"\xff\xfe no newline \xe5");
    let all = view(&mut Pager::new(doc(&bytes), false), 40, 20);
    assert_eq!(
        all,
        [
            "a",
            "",
            "検索結果",
            "b",
            "    \\u{1b}[2Jc",
            "\u{fffd}\u{fffd} no newline \u{fffd}",
        ]
    );

    for size in 1..=bytes.len() {
        let mut pieces = Doc::new(Kind::Plain);
        for piece in bytes.chunks(size) {
            pieces.push(piece);
        }
        assert_eq!(pieces.len(), 6, "pieces of {size}");
        let shown = view(&mut Pager::new(pieces, false), 40, 20);
        assert_eq!(shown, all, "pieces of {size}");
    }
}

#[test]
fn a_very_long_line_is_shown_whole_and_costs_no_more_than_the_part_in_view() {
    let long = "検".repeat(1_000_000);
    let mut pager = Pager::new(doc(long.as_bytes()), false);

    let top = view(&mut pager, 20, 4);
    assert!(pager.doc.take_formatted() < 10 * MAX_LINE);
    assert_eq!(top, vec!["検".repeat(10); 4]);

    pager.go_to_end();
    let end = view(&mut pager, 20, 4);
    assert!(pager.doc.take_formatted() < 10 * MAX_LINE);
    assert!(!end.concat().contains('\u{fffd}'), "{end:?}");

    // Nothing is lost where the line is split.
    let split = doc("検".repeat(MAX_LINE).as_bytes());
    let mut count = 0;
    for line in 0..split.len() {
        count += split.rows(line, 20).concat().chars().count();
    }
    assert_eq!(count, MAX_LINE);
}

#[test]
fn scrolling_goes_row_by_row_and_stops_at_both_ends() {
    let mut pager = Pager::new(doc(b"1\nabcdef\n3\n4\n5\n"), false);
    assert_eq!(view(&mut pager, 3, 3), ["1", "abc", "def"]);

    pager.scroll(2);
    assert_eq!(view(&mut pager, 3, 3), ["def", "3", "4"]);
    pager.scroll(100);
    assert_eq!(view(&mut pager, 3, 3), ["3", "4", "5"]);
    pager.scroll(-1);
    assert_eq!(view(&mut pager, 3, 3), ["def", "3", "4"]);
    pager.scroll(-100);
    assert_eq!(view(&mut pager, 3, 3), ["1", "abc", "def"]);
    pager.half_page(true);
    assert_eq!(view(&mut pager, 3, 3), ["abc", "def", "3"]);
}

#[test]
fn the_keys_of_a_dialog_scroll_its_text() {
    let control = |char| KeyEvent::new(KeyCode::Char(char), KeyModifiers::CONTROL);
    let plain = |char| KeyEvent::from(KeyCode::Char(char));
    let mut pager = Pager::new(doc(b"1\n2\n3\n4\n5\n6\n7\n8\n9\n"), false);
    assert_eq!(view(&mut pager, 3, 4)[0], "1");
    for (key, first) in [
        (plain('j'), "2"),
        (KeyCode::Down.into(), "3"),
        (plain('k'), "2"),
        (KeyCode::Up.into(), "1"),
        (control('d'), "3"),
        // Without ctrl, these two are no keys of the text, and with it, the others are none.
        (plain('d'), "3"),
        (plain('u'), "3"),
        (control('j'), "3"),
        (control('G'), "3"),
        (control('u'), "1"),
        (plain('G'), "6"),
        (plain('g'), "1"),
        (KeyCode::End.into(), "6"),
        (KeyCode::Home.into(), "1"),
    ] {
        pager.key(key);
        assert_eq!(view(&mut pager, 3, 4)[0], first, "{key:?}");
    }
}

#[test]
fn the_end_stays_in_view_when_text_comes_unless_the_user_went_up() {
    let mut pager = Pager::new(doc(b"1\n2\n3\n"), true);
    assert_eq!(view(&mut pager, 5, 2), ["2", "3"]);
    pager.doc.push(b"4\n");
    assert_eq!(view(&mut pager, 5, 2), ["3", "4"]);

    pager.scroll(-1);
    pager.doc.push(b"5\n");
    assert_eq!(view(&mut pager, 5, 2), ["2", "3"]);

    pager.scroll(10);
    pager.doc.push(b"6\n");
    assert_eq!(view(&mut pager, 5, 2), ["5", "6"]);
}

#[test]
fn an_empty_text_and_an_area_without_room_show_nothing() {
    assert_eq!(view(&mut Pager::new(doc(b""), true), 5, 2), [""; 0]);
    assert_eq!(doc(b"").len(), 0);
    let mut pager = Pager::new(doc("検\n".as_bytes()), true);
    for (columns, rows) in [(0, 0), (0, 3), (3, 0), (1, 1)] {
        view(&mut pager, columns, rows);
        pager.scroll(1);
        pager.scroll(-1);
    }
}

#[test]
fn the_rest_of_a_long_line_is_of_the_same_kind_as_its_beginning() {
    use LineKind::{Added, Hunk, Plain, Removed};
    let mut patch = Doc::new(Kind::Patch);
    patch.push(format!("@@ -1 +1 @@\n+{}\n-x\n y\n", "-".repeat(3 * MAX_LINE)).as_bytes());

    let kinds: Vec<_> = (0..patch.len()).map(|line| patch.line_kind(line)).collect();

    assert_eq!(kinds, [Hunk, Added, Added, Added, Added, Removed, Plain]);
}

#[test]
fn a_search_goes_round_in_both_directions_and_takes_the_forms_of_a_word_for_the_same() {
    let text = "one\ntwo ガード\nthree\nTWO ｶﾞｰﾄﾞ\nfive\n";
    let mut pager = Pager::new(doc(text.as_bytes()), false);
    let mut go = |needle: &str, forward| {
        view(&mut pager, 20, 2);
        let found = pager.find(&fold(needle), forward);
        view(&mut pager, 20, 2);
        let at: Vec<usize> = (0..5).filter(|&line| pager.points_at(line)).collect();
        (found, at)
    };

    assert_eq!(go("ガード", true), (true, vec![1]));
    assert_eq!(go("ガード", true), (true, vec![3]));
    assert_eq!(go("ガード", true), (true, vec![1]), "round");
    assert_eq!(go("two", false), (true, vec![3]), "back, round");
    assert_eq!(go("two", false), (true, vec![1]));
    assert_eq!(go("six", true), (false, vec![1]), "nothing moves");
}

#[test]
fn a_search_begins_at_what_is_in_view_and_brings_the_line_into_view() {
    let lines = (0..100).map(|line| format!("line {line}\n"));
    let lines = lines.collect::<Vec<_>>().concat();
    let mut pager = Pager::new(doc(lines.as_bytes()), false);
    view(&mut pager, 20, 9);
    pager.scroll(50);
    view(&mut pager, 20, 9);

    assert!(pager.find("line 1", true));
    let shown = view(&mut pager, 20, 9);
    assert_eq!(shown[0], "line 0", "there is none after line 50");

    assert!(pager.find("line 70", true));
    assert_eq!(view(&mut pager, 20, 9)[3], "line 70", "with lines above it");

    let mut empty = Pager::new(doc(b""), false);
    assert!(!empty.find("a", true));
    assert!(!empty.find("a", false));
}

fn prose(text: &str) -> Pager {
    Pager::new(doc(text.as_bytes()).broken(Breaks::BetweenWords), false)
}

#[test]
fn a_text_in_sentences_is_broken_between_words_and_a_log_at_the_last_column() {
    let text = "alpha beta gamma\n";
    assert_eq!(view(&mut prose(text), 10, 5), ["alpha beta", "gamma"]);
    assert_eq!(view(&mut prose(text), 11, 5), ["alpha beta ", "gamma"]);
    assert_eq!(view(&mut prose(text), 16, 5), ["alpha beta gamma"]);
    let log = &mut Pager::new(doc(text.as_bytes()), false);
    assert_eq!(view(log, 10, 5), ["alpha beta", " gamma"]);
    // The space at the end of a row is not drawn, but it is in the line.
    let rows = prose(text).view(10, 5, None);
    let froms: Vec<usize> = rows.iter().map(|row| row.from).collect();
    assert_eq!(froms, [0, 11]);
    let rows = prose(text).view(5, 5, None);
    let froms: Vec<usize> = rows.iter().map(|row| row.from).collect();
    assert_eq!(froms, [0, 6, 11]);
}

/// The indent is only drawn: the rows together are the line as it was given.
#[test]
fn a_line_goes_on_below_its_indent_and_is_found_as_it_was_given() {
    let mut doc = Doc::new(Kind::Styled).broken(Breaks::BetweenWords);
    doc.add_hanging(LineKind::Plain, 6, "09:31 alpha beta gamma");
    doc.add(LineKind::Quiet, "alpha beta gamma");
    doc.add_hanging(LineKind::Plain, 6, "");
    let mut pager = Pager::new(doc, false);
    let needle = fold("beta gamma");
    let rows = pager.view(14, 9, Some(&needle));
    let shown: Vec<_> = { rows.iter() }
        .map(|row| (row.line, row.from, row.indent, row.text.as_str()))
        .collect();
    let expected = [
        (0, 0, 0, "09:31 alpha "),
        (0, 12, 6, "beta "),
        (0, 17, 6, "gamma"),
        (1, 0, 0, "alpha beta "),
        (1, 11, 0, "gamma"),
        (2, 0, 0, ""),
    ];
    assert_eq!(shown, expected);
    let found = rows[..3].iter().enumerate();
    let found: Vec<_> = found
        .flat_map(|(at, row)| row.found.iter().map(move |it| (at, it.start, it.end)))
        .collect();
    assert_eq!(found, [(1, 0, 5), (2, 0, 5)]);
    assert!(pager.find(&needle, true));
    assert!(pager.points_at(0));

    // The space that hangs after a full row is not drawn below the indent either.
    let mut doc = Doc::new(Kind::Styled).broken(Breaks::BetweenWords);
    doc.add_hanging(LineKind::Plain, 6, "09:31 alpha gammas delta");
    let rows = Pager::new(doc, false).view(12, 9, None);
    let shown: Vec<_> = rows.iter().map(|row| row.text.as_str()).collect();
    assert_eq!(shown, ["09:31 alpha ", "gammas", "delta"]);

    // Half of a very narrow place stays for the text.
    for (columns, indent) in [(4, 2), (1, 0)] {
        let rows = pager.view(columns, 99, None);
        let rows: Vec<_> = rows.iter().filter(|row| row.line == 0).collect();
        let text: String = rows.iter().map(|row| row.text.as_str()).collect();
        assert_eq!(text.replace(' ', ""), "09:31alphabetagamma");
        assert_eq!(rows[0].indent, 0);
        assert!(rows[1..].iter().all(|row| row.indent == indent));
    }
}

#[test]
fn scrolling_and_another_width_go_by_the_rows_between_words() {
    let mut pager = prose("one two three\nfour\n");
    assert_eq!(view(&mut pager, 7, 2), ["one two", "three"]);
    pager.scroll(1);
    assert_eq!(view(&mut pager, 7, 2), ["three", "four"]);
    pager.scroll(-1);
    pager.half_page(true);
    assert_eq!(view(&mut pager, 7, 2), ["three", "four"]);
    // In fewer columns the same text has more rows, each a word.
    pager.go_to_start();
    assert_eq!(view(&mut pager, 5, 4), ["one ", "two ", "three", "four"]);
    pager.scroll(2);
    assert_eq!(view(&mut pager, 5, 2), ["three", "four"]);
    pager.go_to_end();
    assert_eq!(view(&mut pager, 13, 2), ["one two three", "four"]);
    assert_eq!(view(&mut pager, 4, 3), ["thre", "e", "four"]);
}

#[test]
fn what_was_found_over_a_break_between_words_is_marked_in_both_rows() {
    let mut pager = prose("alpha beta gamma\nbeta\n");
    let needle = fold("BETA GAMMA");
    assert!(pager.find(&needle, true));
    let rows = pager.view(10, 5, Some(&needle));
    let found: Vec<Vec<(usize, usize)>> = { rows.iter() }
        .map(|row| row.found.iter().map(|at| (at.start, at.end)).collect())
        .collect();
    // The space that hangs after the first row is the eleventh grapheme.
    assert_eq!(found, [vec![(6, 11)], vec![(0, 5)], vec![]]);
    assert!(pager.points_at(0));
    assert!(!pager.find(&fold("beta  gamma"), true));
}

#[test]
fn what_was_found_is_marked_also_where_a_row_ends_inside_it() {
    let mut pager = Pager::new(doc("ab検索cd ABCD\n".as_bytes()), false);

    let mut marked = |needle: &str| {
        let rows = pager.view(5, 5, Some(&fold(needle)));
        let marked = rows.iter().map(|row| {
            let graphemes = row.text.graphemes(true).enumerate();
            let found = |at| row.found.iter().any(|range| range.contains(&at));
            graphemes
                .map(|(at, grapheme)| if found(at) { "^" } else { grapheme })
                .collect::<String>()
        });
        marked.collect::<Vec<_>>()
    };

    assert_eq!(marked("索ＣＤ"), ["ab検", "^^^ ", "ABCD"]);
    assert_eq!(marked("cd a"), ["ab検", "索^^^", "^BCD"]);
    assert_eq!(marked("CD"), ["ab検", "索^^ ", "AB^^"]);
}

#[test]
fn a_patch_leads_to_the_line_of_the_new_file() {
    let mut patch = Doc::new(Kind::Patch);
    patch.push(b"file a\n@@ -1,3 +1,3 @@\n one\n-two\n+2\n three\n@@ -9 +20,2 @@ fn\n+x\n y\n");

    let lines = [1, 2, 3, 4, 20, 21, 22].map(|number| patch.line_of(number));

    assert_eq!(
        lines,
        [Some(2), Some(4), Some(5), None, Some(7), Some(8), None]
    );
    assert_eq!(doc(b"no patch\n").line_of(1), None);
}

#[test]
fn a_line_of_a_log_that_reports_a_failure_is_one() {
    let mut log = Doc::new(Kind::Log);
    log.push(b"test a ... ok\ntest b ... FAILED\nerror[E1]: no\nthread panicked at\nno error\n");

    let failures: Vec<bool> = (0..log.len())
        .map(|line| log.line_kind(line) == LineKind::Failure)
        .collect();

    assert_eq!(failures, [false, true, true, true, false]);
}

#[test]
fn a_styled_text_keeps_the_kind_of_each_line_also_where_a_line_is_split() {
    let long = "x".repeat(MAX_LINE + 10);
    let doc = Doc::styled([
        (LineKind::Waits, "first"),
        (LineKind::Plain, "a line\nbreak is a space"),
        (LineKind::Author, &long),
        (LineKind::Quiet, "last"),
    ]);

    // The long line is two, and both are of its kind.
    let kinds: Vec<LineKind> = (0..doc.len()).map(|line| doc.line_kind(line)).collect();
    assert_eq!(
        kinds,
        [
            LineKind::Waits,
            LineKind::Plain,
            LineKind::Author,
            LineKind::Author,
            LineKind::Quiet,
        ]
    );
    assert_eq!(doc.rows(1, 40), ["a line break is a space"]);
}

#[test]
fn a_pager_keeps_its_place_when_it_shows_another_text() {
    let lines = |count: usize, mark: &str| {
        let lines: Vec<String> = (0..count).map(|line| format!("{mark} {line}")).collect();
        Doc::styled(lines.iter().map(|line| (LineKind::Plain, line.as_str())))
    };
    let mut pager = Pager::new(lines(50, "old"), false);
    view(&mut pager, 20, 5);
    pager.scroll(10);

    pager.replace(lines(50, "new"));

    assert_eq!(
        view(&mut pager, 20, 5),
        ["new 10", "new 11", "new 12", "new 13", "new 14"]
    );
    // A text that is shorter than the place keeps the end in view.
    pager.replace(lines(8, "short"));
    assert_eq!(
        view(&mut pager, 20, 5),
        ["short 3", "short 4", "short 5", "short 6", "short 7"]
    );
}
