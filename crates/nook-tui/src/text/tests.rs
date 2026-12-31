use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

use super::{
    fit, fit_end, fit_row, fold, sentence, width, word_rows, wrap, wrap_between_words, wrap_words,
};
use crate::fixtures::LANGUAGES;

#[test]
fn a_text_that_fits_is_kept_and_one_that_does_not_ends_with_an_ellipsis() {
    assert_eq!(fit("short", 5), "short");
    assert_eq!(fit("shorter", 5), "shor…");
    assert_eq!(fit("anything", 1), "…");
    assert_eq!(fit("anything", 0), "");
}

#[test]
fn a_wide_character_is_never_cut_in_two() {
    assert_eq!(fit("検索結果", 4), "検…");
    assert_eq!(fit("検索結果", 8), "検索結果");
    assert_eq!(width("検索結果"), 8);
    assert_eq!(fit("検", 1), "…");
}

#[test]
fn a_text_is_as_wide_as_its_clusters_also_if_it_is_only_counted() {
    for first in '\0'..='\u{ff}' {
        for next in ["", "a", "\n", "\u{301}", "検"] {
            let text = format!("{first}{next}");
            let clusters = text.graphemes(true).map(UnicodeWidthStr::width);
            assert_eq!(width(&text), clusters.sum::<usize>(), "{text:?}");
        }
    }
}

#[test]
fn a_cluster_stays_whole_or_goes() {
    let family = "👨\u{200d}👩\u{200d}👧";
    let thai = "ที่";
    let combined = "e\u{301}";
    for text in [family, thai, combined] {
        for columns in 0..8 {
            let fitted = fit(&format!("{text}{text}{text}"), columns);
            assert!(width(&fitted) <= columns, "{fitted:?} in {columns}");
            let kept = fitted.trim_end_matches('…');
            let whole = (0..=3).any(|count| kept == text.repeat(count));
            assert!(whole, "{kept:?} is not whole copies of {text:?}");
        }
    }
}

#[test]
fn control_characters_and_direction_overrides_are_escaped() {
    assert_eq!(fit("a\u{1b}[2Jb", 20), "a\\u{1b}[2Jb");
    assert_eq!(fit("a\u{202e}b", 20), "a\\u{202e}b");
    assert_eq!(fit("a\nb", 20), "a b");
}

#[test]
fn a_text_of_a_megabyte_is_cut_without_reading_all_of_it() {
    let text = "x".repeat(1 << 20);
    assert_eq!(fit(&text, 10), "xxxxxxxxx…");
    let combining = "e".to_owned() + &"\u{301}".repeat(1 << 20);
    assert!(width(&fit(&combining, 10)) <= 10);
    assert_eq!(wrap(&text, 10, 2), ["xxxxxxxxxx", "xxxxxxxxx…"]);
}

#[test]
fn a_path_that_is_cut_keeps_its_end() {
    assert_eq!(fit_end("src/auth/login.rs", 17), "src/auth/login.rs");
    assert_eq!(fit_end("src/auth/login.rs", 10), "…/login.rs");
    assert_eq!(fit_end("設計/検索結果.md", 8), "…結果.md");
    assert_eq!(fit_end("a\u{1b}[2J", 5), "…}[2J");
    assert_eq!(fit_end("abc", 1), "…");
    assert_eq!(fit_end("abc", 0), "");
    assert_eq!(fit_end("", 3), "");
    let huge = format!("{}end.rs", "x/".repeat(1 << 20));
    assert_eq!(fit_end(&huge, 8), "…/end.rs");
}

#[test]
fn wrapping_fills_the_lines_and_marks_what_does_not_fit() {
    assert_eq!(wrap("abcdef", 3, 2), ["abc", "def"]);
    assert_eq!(wrap("abcdefg", 3, 2), ["abc", "de…"]);
    assert_eq!(wrap("abc", 3, 2), ["abc"]);
    assert_eq!(wrap("", 3, 2), Vec::<String>::new());
    assert_eq!(wrap("abc", 0, 2), Vec::<String>::new());
    assert_eq!(wrap("abc", 3, 0), Vec::<String>::new());
    assert_eq!(wrap("検索結果", 3, 3), ["検", "索", "結…"]);
}

#[test]
fn a_sentence_is_wrapped_between_words_and_a_word_that_is_too_wide_is_cut() {
    let said = "Nothing is deleted: the repository, and its branches.";
    assert_eq!(
        wrap_words(said, 24, 3),
        [
            "Nothing is deleted: the",
            "repository, and its",
            "branches."
        ]
    );
    assert_eq!(
        wrap_words(said, 24, 2),
        ["Nothing is deleted: the", "repository, and its…"]
    );
    assert_eq!(wrap_words("a  b\nc", 5, 2), ["a b c"]);
    assert_eq!(wrap_words("abcdefgh ij", 5, 3), ["abcd…", "ij"]);
    assert_eq!(wrap_words("", 5, 2), Vec::<String>::new());
    assert_eq!(wrap_words("abc", 0, 2), Vec::<String>::new());
    assert_eq!(wrap_words("abc", 5, 0), Vec::<String>::new());
    assert_eq!(wrap_words("検索 結果", 4, 3), ["検索", "結果"]);
    let huge = "word ".repeat(1 << 20);
    assert_eq!(wrap_words(&huge, 12, 2), ["word word", "word word…"]);
}

/// The rows of `text` in `columns` as they are drawn.
fn drawn(text: &str, columns: usize) -> Vec<String> {
    let rows = word_rows(text, columns);
    rows.iter().map(|row| fit_row(row, columns)).collect()
}

#[test]
fn rows_end_between_words_and_the_space_there_hangs_after_the_row() {
    assert_eq!(word_rows("ab cd", 5), ["ab cd"]);
    assert_eq!(word_rows("ab cd", 4), ["ab ", "cd"]);
    assert_eq!(word_rows("ab cd", 3), ["ab ", "cd"]);
    assert_eq!(word_rows("ab c", 4), ["ab c"]);
    assert_eq!(word_rows("ab c", 3), ["ab ", "c"]);
    assert_eq!(word_rows("ab cd", 2), ["ab ", "cd"]);
    assert_eq!(word_rows("ab  cd", 3), ["ab  ", "cd"]);
    assert_eq!(drawn("ab  cd", 3), ["ab ", "cd"]);
    assert_eq!(drawn("ab cd", 2), ["ab", "cd"]);
    // A word that is wider than a row is cut, as in a log.
    assert_eq!(word_rows("abcdefgh ij", 5), ["abcde", "fgh ", "ij"]);
    assert_eq!(word_rows("ab abcdefgh", 5), ["ab ", "abcde", "fgh"]);
    // The spaces that indent a line stay, and so does the rest of its first word.
    assert_eq!(word_rows("  a bc", 4), ["  a ", "bc"]);
    assert_eq!(word_rows("    indented", 6), ["    in", "dented"]);
    assert_eq!(word_rows("ab   ", 2), ["ab"]);
    assert_eq!(word_rows("a\u{1b}b c", 8), ["a\\u{1b}b ", "c"]);
    assert_eq!(word_rows("", 5), Vec::<String>::new());
    assert_eq!(word_rows("abc", 0), Vec::<String>::new());
    assert_eq!(word_rows("検", 1), ["検"]);
    assert_eq!(drawn("検 a", 1), ["", "a"]);
    // A wide space that does not fit hangs as well, and no word follows it there.
    assert_eq!(word_rows("abcd\u{3000}e", 5), ["abcd\u{3000}", "e"]);
    assert_eq!(word_rows("abcd\u{3000}e", 7), ["abcd\u{3000}e"]);
}

#[test]
fn text_without_spaces_is_broken_at_a_wide_character_but_not_before_a_closing_mark() {
    assert_eq!(word_rows("検索結果を", 4), ["検索", "結果", "を"]);
    assert_eq!(word_rows("検索結果を", 5), ["検索", "結果", "を"]);
    assert_eq!(word_rows("検索。結果", 4), ["検", "索。", "結果"]);
    assert_eq!(word_rows("検索、結果」", 6), ["検索、", "結果」"]);
    assert_eq!(word_rows("abc日本", 4), ["abc", "日本"]);
    assert_eq!(word_rows("日本abc", 4), ["日本", "abc"]);
    assert_eq!(word_rows("日本abc", 5), ["日本", "abc"]);
}

#[test]
fn a_word_with_wide_clusters_of_narrow_letters_is_kept_whole() {
    // Each of these takes two columns, but it is a part of a word.
    for cluster in ["क्र", "फ़ि", "ल्ट", "जो"] {
        assert_eq!(width(cluster), 2, "{cluster}");
    }
    assert_eq!(word_rows("नए क्रम में", 5), ["नए ", "क्रम में"]);
    assert_eq!(word_rows("और फ़िल्टर जोड़ें", 7), ["और ", "फ़िल्टर ", "जोड़ें"]);
    // Like any other word, one that is wider than a row is cut.
    assert_eq!(word_rows("फ़िल्टर", 4), ["फ़िल्ट", "र"]);
    // A flag is made of narrow characters, too, but not of letters.
    assert_eq!(word_rows("🇯🇵ab", 3), ["🇯🇵", "ab"]);
}

#[test]
fn a_korean_word_is_kept_whole_although_its_syllables_are_wide() {
    assert_eq!(word_rows("검색 결과를", 10), ["검색 ", "결과를"]);
    assert_eq!(word_rows("검색 결과를", 11), ["검색 결과를"]);
    assert_eq!(word_rows("새 PR을", 6), ["새 ", "PR을"]);
    // Like any other word, one that is wider than a row is cut.
    assert_eq!(word_rows("추가합니다", 6), ["추가합", "니다"]);
    // The first and the last wide letter of each block of Hangul.
    for letter in [
        "\u{1100}", "\u{115f}", "\u{3131}", "\u{318e}", "\u{a960}", "\u{a97c}", "\u{ac00}",
        "\u{d7a3}",
    ] {
        assert_eq!(width(letter), 2, "{letter:?}");
        let word = format!("a{letter}");
        assert_eq!(word_rows(&format!("b {word}"), 4), ["b ", &word]);
    }
    // Chinese characters in the same text are broken as in Chinese.
    assert_eq!(word_rows("가나 漢字", 7), ["가나 漢", "字"]);
}

#[test]
fn half_width_katakana_is_broken_at_a_letter_with_a_sound_mark() {
    assert_eq!(word_rows("ﾍﾟｰｼﾞとﾀﾞｯｼｭ", 9), ["ﾍﾟｰｼﾞとﾀﾞ", "ｯｼｭ"]);
    // The first and the last letter.
    assert_eq!(word_rows("abｦﾞ", 3), ["ab", "ｦﾞ"]);
    assert_eq!(word_rows("abﾝﾞ", 3), ["ab", "ﾝﾞ"]);
}

#[test]
fn thai_is_broken_at_its_spaces_and_cut_only_if_it_is_wider_than_a_row() {
    // This letter takes two columns, but it is a part of a word.
    assert_eq!(width("น้ำ"), 2);
    assert_eq!(word_rows("กรอง น้ำหนัก", 9), ["กรอง ", "น้ำหนัก"]);
    assert_eq!(word_rows("กรอง หนักน้ำ", 9), ["กรอง ", "หนักน้ำ"]);
    assert_eq!(word_rows("กรองน้ำหนัก", 6), ["กรองน้ำ", "หนัก"]);
    assert_eq!(word_rows("กรองน้ำหนัก", 7), ["กรองน้ำห", "นัก"]);
}

#[test]
fn languages_with_spaces_keep_their_words_and_others_fill_their_rows() {
    let text_of = |name: &str| LANGUAGES.iter().find(|(it, _)| *it == name).unwrap().1;
    for columns in 3..=60 {
        for language in ["Hindi", "Korean", "Thai"] {
            let text = text_of(language);
            let rows = word_rows(text, columns);
            for word in text.split(' ').filter(|word| width(word) <= columns) {
                let is_whole = rows.iter().any(|row| row.contains(word));
                assert!(is_whole, "{word} in {columns}: {rows:?}");
            }
        }
        for language in ["Chinese", "Japanese"] {
            let rows = word_rows(text_of(language), columns);
            for pair in rows.windows(2) {
                // A mark that closes takes what is before it to the next row.
                let mut next = pair[1].graphemes(true);
                let first = next.next().unwrap();
                let mark = next.next().filter(|it| ["，", "。"].contains(it));
                let more = width(first) + mark.map_or(0, width);
                let is_full = width(&pair[0]) + more > columns;
                assert!(is_full, "{language} in {columns}: {rows:?}");
            }
        }
    }
}

#[test]
fn a_sentence_is_broken_where_a_person_reads_it_as_one() {
    let said = "If the server closes the connection while send() waits, the loop in \
                src/mailer.rs never ends. I did not change it, because the task is about \
                the logger.";
    assert_eq!(
        drawn(said, 60),
        [
            "If the server closes the connection while send() waits, the ",
            "loop in src/mailer.rs never ends. I did not change it, ",
            "because the task is about the logger.",
        ]
    );
    for columns in [120, 80, 60, 59, 40, 13, 12, 5] {
        let rows = word_rows(said, columns);
        assert_eq!(rows.concat(), said, "in {columns}");
        crate::fixtures::assert_between_words(&rows, columns);
    }
}

#[test]
fn a_wrapped_text_that_does_not_fit_ends_with_an_ellipsis() {
    assert_eq!(wrap_between_words("ab cd ef", 3, 3), ["ab ", "cd ", "ef"]);
    assert_eq!(wrap_between_words("ab cd ef", 3, 2), ["ab ", "cd…"]);
    assert_eq!(wrap_between_words("ab cd ef", 2, 2), ["ab", "c…"]);
    assert_eq!(wrap_between_words("ab", 3, 0), Vec::<String>::new());
}

#[test]
fn text_of_every_language_is_broken_between_words_and_keeps_its_width() {
    for (language, text) in LANGUAGES {
        let clusters: Vec<&str> = text.graphemes(true).collect();
        // No cluster of the texts is wider than 3 columns.
        for columns in 3..=40 {
            let rows = word_rows(text, columns);
            let all: Vec<&str> = rows.iter().flat_map(|row| row.graphemes(true)).collect();
            assert_eq!(all, clusters, "{language} in {columns}");
            crate::fixtures::assert_between_words(&rows, columns);
            let shown = drawn(text, columns);
            assert!(shown.iter().all(|row| width(row) <= columns), "{language}");
        }
    }
}

#[test]
fn text_of_every_language_is_cut_and_wrapped_between_clusters() {
    for (language, text) in LANGUAGES {
        let clusters: Vec<&str> = text.graphemes(true).collect();
        for columns in 1..=40 {
            let fitted = fit(text, columns);
            assert!(width(&fitted) <= columns, "{language} in {columns}");
            let kept: Vec<&str> = fitted.trim_end_matches('…').graphemes(true).collect();
            assert!(clusters.starts_with(&kept), "{language} in {columns}");
        }
        // No cluster of the texts is wider than 3 columns.
        for columns in 3..=40 {
            let lines = wrap(text, columns, 100);
            let wrapped: Vec<&str> = lines.iter().flat_map(|line| line.graphemes(true)).collect();
            assert_eq!(wrapped, clusters, "{language} in {columns}");
            assert!(lines.iter().all(|line| width(line) <= columns));
        }
    }
}

#[test]
fn forms_of_a_word_that_a_person_takes_for_the_same_fold_to_the_same() {
    for (one, other) in [
        ("ガード", "ｶﾞｰﾄﾞ"),
        ("ガード", "カ\u{3099}ート\u{3099}"),
        ("login", "ＬＯＧＩＮ"),
        ("café", "CAFE\u{301}"),
        (
            "한국어",
            "\u{1112}\u{1161}\u{11ab}\u{1100}\u{116e}\u{11a8}\u{110b}\u{1165}",
        ),
        ("straße", "STRASSE"),
        ("5 ㎆", "5 mb"),
        ("οδος", "ΟΔΟΣ"),
    ] {
        assert_eq!(fold(one), fold(other), "{one} {other}");
    }
    assert_ne!(fold("ガード"), fold("カード"));
}

#[test]
fn a_sentence_begins_with_a_capital_letter_unless_its_first_word_is_a_name() {
    let said = [
        ("waits for a slot", "Waits for a slot"),
        ("it isn't there", "It isn't there"),
        ("today, or later", "Today, or later"),
        ("don't", "Don't"),
        ("Approve", "Approve"),
        ("✓ ready to merge", "✓ Ready to merge"),
        ("6 need you", "6 need you"),
        ("test: exit code 1", "test: exit code 1"),
        ("refs/heads/x moved", "refs/heads/x moved"),
        ("\"mutants\" failed", "\"mutants\" failed"),
        ("config.toml changed", "config.toml changed"),
        ("docs/spec/auth.md", "docs/spec/auth.md"),
        ("`git` is missing", "`git` is missing"),
        ("nook looks for it", "nook looks for it"),
        ("nook's own agent", "nook's own agent"),
        ("検索", "検索"),
        ("", ""),
    ];
    for (text, expected) in said {
        assert_eq!(sentence(text), expected);
    }
}
