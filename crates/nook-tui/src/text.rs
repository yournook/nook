//! Measuring, cutting and wrapping the text of tasks, and comparing what the user
//! types.
//!
//! Everything a task brings (its prompt, its reason, its branch) goes through
//! here before it is drawn. It is escaped, so that it cannot change the
//! screen, and then measured and cut by grapheme cluster, because a letter of
//! Thai or an emoji family is several code points but one thing on the screen.
//! Only as much of a text as can be shown is looked at, so that a prompt of a
//! megabyte costs no more than a short one.

use std::ops::Range;

use nook_client::text::one_line;
use unicode_normalization::UnicodeNormalization;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

/// The mark that replaces what was cut.
const ELLIPSIS: &str = "…";

/// How many characters of a text are looked at for each column that is to be
/// filled. A grapheme cluster that has more than this is shown cut, which is no
/// loss.
const CHARS_PER_COLUMN: usize = 16;

/// The width of `text` in columns. It is the sum over the grapheme clusters,
/// which are drawn one by one. Everything that measures text uses this, several times for
/// each text of a drawing, so the most usual characters are only counted.
pub(crate) fn width(text: &str) -> usize {
    if text.bytes().all(|byte| matches!(byte, b' '..=b'~')) {
        return text.len();
    }
    text.graphemes(true).map(UnicodeWidthStr::width).sum()
}

/// `raw` on one line of at most `columns` columns. What does not fit is
/// replaced by an ellipsis.
pub(crate) fn fit(raw: &str, columns: usize) -> String {
    let (text, is_cut) = start_of(raw, looked_at(columns));
    if is_cut || width(&text) > columns {
        with_ellipsis(&text, columns)
    } else {
        text
    }
}

/// Like [`fit`], but what does not fit is cut off at the beginning. The end of a
/// path says more than its beginning.
pub(crate) fn fit_end(raw: &str, columns: usize) -> String {
    let start = raw.char_indices().rev().nth(looked_at(columns) - 1);
    let start = start.map_or(0, |(start, _)| start);
    let text = one_line(&raw[start..]);
    if start == 0 && width(&text) <= columns {
        return text;
    }
    let Some(room) = columns.checked_sub(width(ELLIPSIS)) else {
        return String::new();
    };
    let mut used = 0;
    let kept = text.graphemes(true).rev().take_while(|grapheme| {
        used += width(grapheme);
        used <= room
    });
    let kept: usize = kept.map(str::len).sum();
    format!("{ELLIPSIS}{}", &text[text.len() - kept..])
}

/// `raw` as at most `rows` lines of at most `columns` columns. If there is
/// more, the last line ends with an ellipsis.
pub(crate) fn wrap(raw: &str, columns: usize, rows: usize) -> Vec<String> {
    let (text, mut is_cut) = start_of(raw, looked_at(columns.saturating_mul(rows)));
    let mut lines: Vec<String> = Vec::new();
    for grapheme in text.graphemes(true) {
        match lines.last_mut() {
            // Nothing of this width can be shown on a line.
            _ if width(grapheme) > columns => is_cut = true,
            Some(line) if width(line) + width(grapheme) <= columns => line.push_str(grapheme),
            _ => lines.push(grapheme.to_owned()),
        }
    }
    limited(lines, columns, rows, is_cut)
}

/// `raw` as at most `rows` lines of at most `columns` columns, broken between
/// words, so that a sentence is read as one. A word that is wider than a line is
/// cut. If there is more, the last line ends with an ellipsis.
pub(crate) fn wrap_words(raw: &str, columns: usize, rows: usize) -> Vec<String> {
    let (text, is_cut) = start_of(raw, looked_at(columns).saturating_mul(rows));
    let words = text.split_whitespace().map(|word| fit(word, columns));
    let mut lines: Vec<String> = Vec::new();
    for word in words.filter(|word| !word.is_empty()) {
        match lines.last_mut() {
            Some(line) if width(line) + 1 + width(&word) <= columns => {
                line.push(' ');
                line.push_str(&word);
            }
            _ => lines.push(word),
        }
    }
    limited(lines, columns, rows, is_cut)
}

/// The marks that do not begin a row, because they close what comes before them.
const NO_BREAK_BEFORE: &str = "、。，．）」』】〉》！？";

/// `raw`, which is one line, escaped and broken into rows between words, so that a
/// sentence is read as one. Chinese, Japanese, and emoji are broken at any wide
/// character. A word that is wider than a row is cut. Every grapheme is in a row, so
/// that the rows are the line: the spaces where a row ends hang after it, beyond
/// `columns` if they do not fit, and no row but the first begins with one. Use
/// [`fit_row`] to draw a row.
pub(crate) fn word_rows(raw: &str, columns: usize) -> Vec<String> {
    if columns == 0 {
        return Vec::new();
    }
    let text = one_line(raw);
    let cells: Vec<(&str, usize)> = text.graphemes(true).map(|it| (it, width(it))).collect();
    { break_between_words(&cells, columns).into_iter() }
        .map(|row| cells[row].iter().map(|(it, _)| *it).collect())
        .collect()
}

/// Whether a row can end before and after a grapheme that takes `columns`, also without a
/// space: Chinese, Japanese, and emoji are wide and written without spaces. The other wide
/// graphemes are [parts of a word](is_letter_of_a_word).
fn breaks_a_word((grapheme, columns): (&str, usize)) -> bool {
    columns > 1 && !grapheme.starts_with(is_letter_of_a_word)
}

/// Whether a grapheme that begins with `char` is kept with the letters next to it, however
/// wide it is. The ranges are from `Scripts.txt` and `EastAsianWidth.txt` of Unicode.
fn is_letter_of_a_word(char: char) -> bool {
    match char {
        // The wide letters of Hangul. Korean has spaces between its words.
        '\u{1100}'..='\u{115f}'
        | '\u{3131}'..='\u{318e}'
        | '\u{a960}'..='\u{a97c}'
        | '\u{ac00}'..='\u{d7a3}' => true,
        // Half-width katakana is narrow, but two columns wide with a sound mark.
        '\u{ff66}'..='\u{ff9d}' => false,
        // Several narrow letters can be one wide grapheme, such as `क्र` in Hindi and `น้ำ`
        // in Thai.
        _ => char.is_alphabetic() && char.width() == Some(1),
    }
}

/// The rows of [`word_rows`], as ranges of `cells`: the graphemes of one line, each with
/// the columns that it takes.
pub(crate) fn break_between_words(cells: &[(&str, usize)], columns: usize) -> Vec<Range<usize>> {
    let is_space = |at: usize| cells[at].0.trim().is_empty();
    let can_break_before = |at: usize| {
        let (before, after) = (cells[at - 1], cells[at]);
        !is_space(at)
            && !NO_BREAK_BEFORE.contains(after.0)
            && (is_space(at - 1) || breaks_a_word(before) || breaks_a_word(after))
    };
    let mut rows = Vec::new();
    // Where the row begins, how wide it is without the spaces that hang, and where the
    // next row can begin. A row that has only the spaces that indent the line goes on.
    let (mut start, mut used, mut next) = (0, 0, None);
    let mut has_word = false;
    for at in 0..cells.len() {
        if has_word && can_break_before(at) {
            next = Some(at);
        }
        let grapheme_width = cells[at].1;
        if is_space(at) {
            // A wide space that hangs fills the row, too.
            used = columns.min(used + grapheme_width);
            continue;
        }
        if used + grapheme_width > columns && at > start {
            let end = next.unwrap_or(at);
            rows.push(start..end);
            used = cells[end..at].iter().map(|(_, width)| width).sum();
            (start, next) = (end, None);
        }
        used += grapheme_width;
        has_word = true;
    }
    if start < cells.len() {
        rows.push(start..cells.len());
    }
    rows
}

/// What is drawn of a row of [`word_rows`] in `columns`: the row without what hangs
/// beyond them.
pub(crate) fn fit_row(row: &str, columns: usize) -> String {
    let mut used = 0;
    let shown = row.graphemes(true).take_while(|grapheme| {
        used += width(grapheme);
        used <= columns
    });
    shown.collect()
}

/// `raw` as at most `rows` rows of [`word_rows`], as they are drawn. If there is more,
/// the last one ends with an ellipsis.
pub(crate) fn wrap_between_words(raw: &str, columns: usize, rows: usize) -> Vec<String> {
    let all = word_rows(raw, columns).into_iter();
    let all = all.map(|row| fit_row(&row, columns)).collect();
    limited(all, columns, rows, false)
}

/// The first `rows` of `lines`. The last one ends with an ellipsis if there are more, or if
/// the lines themselves `are_cut`.
fn limited(mut lines: Vec<String>, columns: usize, rows: usize, are_cut: bool) -> Vec<String> {
    let is_cut = are_cut || lines.len() > rows;
    lines.truncate(rows);
    if is_cut && let Some(last) = lines.last_mut() {
        *last = with_ellipsis(last, columns);
    }
    lines
}

/// `line`, shortened at its end so that an ellipsis fits after it.
fn with_ellipsis(line: &str, columns: usize) -> String {
    let room = columns.checked_sub(width(ELLIPSIS));
    room.map_or(String::new(), |room| fit_row(line, room) + ELLIPSIS)
}

/// How many characters of a text are looked at to fill `columns`.
fn looked_at(columns: usize) -> usize {
    columns.saturating_add(1).saturating_mul(CHARS_PER_COLUMN)
}

/// The first `characters` of `raw`, escaped, and whether it goes on after them.
fn start_of(raw: &str, characters: usize) -> (String, bool) {
    let end = raw.char_indices().nth(characters);
    let start = end.map_or(raw, |(end, _)| &raw[..end]);
    (one_line(start), end.is_some())
}

/// `text` in the form that is compared when the user looks for something: the
/// same for both cases, for full and half width, and for a letter and its
/// accent in one code point or in two.
pub(crate) fn fold(text: &str) -> String {
    // To upper case first, because some letters have two lower case forms,
    // such as the sigma at the end of a word.
    text.nfkc()
        .flat_map(char::to_uppercase)
        .flat_map(char::to_lowercase)
        .nfkc()
        .collect()
}

#[cfg(test)]
mod tests {
    use unicode_segmentation::UnicodeSegmentation;
    use unicode_width::UnicodeWidthStr;

    use super::{
        fit, fit_end, fit_row, fold, width, word_rows, wrap, wrap_between_words, wrap_words,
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
                let wrapped: Vec<&str> =
                    lines.iter().flat_map(|line| line.graphemes(true)).collect();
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
}
