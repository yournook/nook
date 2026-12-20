//! Measuring, cutting and wrapping the text of tasks, and cleaning and comparing
//! what the user types.
//!
//! Everything a task brings (its prompt, its reason, its branch) goes through
//! here before it is drawn. It is escaped, so that it cannot change the
//! screen, and then measured and cut by grapheme cluster, because a letter of
//! Thai or an emoji family is several code points but one thing on the screen.
//! Only as much of a text as can be shown is looked at, so that a prompt of a
//! megabyte costs no more than a short one.

use nook_client::text::one_line;
use unicode_normalization::UnicodeNormalization;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

/// The mark that replaces what was cut.
const ELLIPSIS: &str = "…";

/// How many characters of a text are looked at for each column that is to be
/// filled. A grapheme cluster that has more than this is shown cut, which is no
/// loss.
const CHARS_PER_COLUMN: usize = 16;

/// The width of `text` in columns. It is the sum over the grapheme clusters,
/// which are drawn one by one. Everything that measures text uses this.
pub(crate) fn width(text: &str) -> usize {
    text.graphemes(true).map(UnicodeWidthStr::width).sum()
}

/// `raw` on one line of at most `columns` columns. What does not fit is
/// replaced by an ellipsis.
pub(crate) fn fit(raw: &str, columns: usize) -> String {
    let (cells, more) = cells(raw, columns);
    let total: usize = cells.iter().map(|(_, width)| width).sum();
    if total <= columns && !more {
        return cells
            .iter()
            .map(|(grapheme, _)| grapheme.as_str())
            .collect();
    }
    let Some(room) = columns.checked_sub(width(ELLIPSIS)) else {
        return String::new();
    };
    let mut fitted = String::new();
    let mut used = 0;
    for (grapheme, width) in &cells {
        if used + width > room {
            break;
        }
        fitted.push_str(grapheme);
        used += width;
    }
    fitted.push_str(ELLIPSIS);
    fitted
}

/// Like [`fit`], but what does not fit is cut off at the beginning. The end of a
/// path says more than its beginning.
pub(crate) fn fit_end(raw: &str, columns: usize) -> String {
    let limit = columns.saturating_add(1).saturating_mul(CHARS_PER_COLUMN);
    let (tail, cut) = match raw.char_indices().rev().nth(limit - 1) {
        Some((start, _)) if start > 0 => (&raw[start..], true),
        _ => (raw, false),
    };
    let (cells, _) = cells(tail, columns);
    let total: usize = cells.iter().map(|(_, width)| width).sum();
    if total <= columns && !cut {
        return cells.into_iter().map(|(grapheme, _)| grapheme).collect();
    }
    let Some(room) = columns.checked_sub(width(ELLIPSIS)) else {
        return String::new();
    };
    let mut used = 0;
    let kept = cells
        .iter()
        .rev()
        .take_while(|(_, width)| {
            used += width;
            used <= room
        })
        .count();
    let end = cells[cells.len() - kept..].iter();
    let end: String = end.map(|(grapheme, _)| grapheme.as_str()).collect();
    format!("{ELLIPSIS}{end}")
}

/// `raw` as at most `rows` lines of at most `columns` columns. If there is
/// more, the last line ends with an ellipsis.
pub(crate) fn wrap(raw: &str, columns: usize, rows: usize) -> Vec<String> {
    let (cells, mut cut) = cells(raw, columns.saturating_mul(rows));
    let mut lines = Vec::new();
    let mut line = String::new();
    let mut used = 0;
    for (grapheme, width) in cells {
        if width > columns {
            // Nothing of this width can be shown on a line.
            cut = true;
            continue;
        }
        if used + width > columns {
            lines.push(std::mem::take(&mut line));
            used = 0;
            if lines.len() == rows {
                cut = true;
                break;
            }
        }
        line.push_str(&grapheme);
        used += width;
    }
    if !line.is_empty() && lines.len() < rows {
        lines.push(line);
    }
    lines.truncate(rows);
    if cut && let Some(last) = lines.last_mut() {
        *last = with_ellipsis(last, columns);
    }
    lines
}

/// `raw` as at most `rows` lines of at most `columns` columns, broken between
/// words, so that a sentence is read as one. A word that is wider than a line is
/// cut. If there is more, the last line ends with an ellipsis.
pub(crate) fn wrap_words(raw: &str, columns: usize, rows: usize) -> Vec<String> {
    // What is looked at is bounded, so that a long text costs no more than a short one.
    let looked_at = columns
        .saturating_add(1)
        .saturating_mul(rows)
        .saturating_mul(CHARS_PER_COLUMN);
    let text = one_line(&raw.chars().take(looked_at).collect::<String>());
    let mut lines: Vec<String> = Vec::new();
    let mut line = String::new();
    let mut is_cut = raw.chars().nth(looked_at).is_some();
    for word in text.split_whitespace() {
        let word = fit(word, columns);
        if !line.is_empty() && width(&line) + 1 + width(&word) > columns {
            lines.push(std::mem::take(&mut line));
            if lines.len() == rows {
                is_cut = true;
                break;
            }
        }
        if !line.is_empty() {
            line.push(' ');
        }
        line.push_str(&word);
    }
    if !line.is_empty() && lines.len() < rows {
        lines.push(line);
    }
    lines.truncate(rows);
    if is_cut && let Some(last) = lines.last_mut() {
        *last = with_ellipsis(last, columns);
    }
    lines
}

/// `line`, shortened at its end so that an ellipsis fits after it.
fn with_ellipsis(line: &str, columns: usize) -> String {
    let Some(room) = columns.checked_sub(width(ELLIPSIS)) else {
        return String::new();
    };
    let mut shortened = String::new();
    let mut used = 0;
    for grapheme in line.graphemes(true) {
        let grapheme_width = width(grapheme);
        if used + grapheme_width > room {
            break;
        }
        shortened.push_str(grapheme);
        used += grapheme_width;
    }
    shortened.push_str(ELLIPSIS);
    shortened
}

/// The graphemes of the escaped start of `raw` with their widths, and whether
/// `raw` goes on beyond what was looked at. `columns` columns are enough to
/// show.
fn cells(raw: &str, columns: usize) -> (Vec<(String, usize)>, bool) {
    let limit = columns.saturating_add(1).saturating_mul(CHARS_PER_COLUMN);
    let (prefix, more) = match raw.char_indices().nth(limit) {
        Some((end, _)) => (&raw[..end], true),
        None => (raw, false),
    };
    let cells = one_line(prefix)
        .graphemes(true)
        .map(|grapheme| (grapheme.to_owned(), width(grapheme)))
        .collect();
    (cells, more)
}

/// `raw` without what could control a terminal, for text that is pasted. Whole
/// escape sequences go, such as the colors of a copied log, and so do the other
/// control characters. Line breaks of every kind become `\n`, because many
/// terminals paste them as `\r`. Tabs stay.
pub(crate) fn plain(raw: &str) -> String {
    let mut plain = String::with_capacity(raw.len());
    let mut rest = raw.chars();
    while let Some(char) = rest.next() {
        match char {
            '\r' => {
                let after = rest.as_str();
                rest = after.strip_prefix('\n').unwrap_or(after).chars();
                plain.push('\n');
            }
            '\u{2028}' | '\u{2029}' => plain.push('\n'),
            '\n' | '\t' => plain.push(char),
            '\u{1b}' => rest = after_escape(rest.as_str()).chars(),
            '\u{9b}' => rest = after_control_sequence(rest.as_str()).chars(),
            '\u{90}' | '\u{98}' | '\u{9d}'..='\u{9f}' => {
                rest = after_control_string(rest.as_str()).chars();
            }
            char if char.is_control() => {}
            char => plain.push(char),
        }
    }
    plain
}

/// What follows the escape sequence whose escape character came before `rest`.
fn after_escape(rest: &str) -> &str {
    if let Some(rest) = rest.strip_prefix('[') {
        return after_control_sequence(rest);
    }
    if let Some(rest) = rest.strip_prefix([']', 'P', 'X', '^', '_']) {
        return after_control_string(rest);
    }
    let end = rest.trim_start_matches(|char| matches!(char, ' '..='/'));
    end.strip_prefix(|char| matches!(char, '0'..='~'))
        .unwrap_or(rest)
}

/// What follows the parameters and the final character of a control sequence.
/// If it has no end, only its start was dropped.
fn after_control_sequence(rest: &str) -> &str {
    rest.trim_start_matches(|char| matches!(char, ' '..='?'))
        .strip_prefix(|char| matches!(char, '@'..='~'))
        .unwrap_or(rest)
}

/// What follows a string for the terminal, such as a title. If it has no end
/// on its line, only its start was dropped, so that no text is lost.
fn after_control_string(rest: &str) -> &str {
    let Some(at) = rest.find(['\u{7}', '\u{1b}', '\u{9c}', '\r', '\n']) else {
        return rest;
    };
    let end = &rest[at..];
    end.strip_prefix(['\u{7}', '\u{9c}'])
        .or_else(|| end.strip_prefix("\u{1b}\\"))
        .unwrap_or(rest)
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

    use super::{fit, fit_end, fold, plain, width, wrap, wrap_words};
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
