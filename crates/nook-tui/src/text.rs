//! Measuring, cutting and wrapping the text of tasks.
//!
//! Everything a task brings (its prompt, its reason, its branch) goes through
//! here before it is drawn. It is escaped, so that it cannot change the
//! screen, and then measured and cut by grapheme cluster, because a letter of
//! Thai or an emoji family is several code points but one thing on the screen.
//! Only as much of a text as can be shown is looked at, so that a prompt of a
//! megabyte costs no more than a short one.

use nook_client::text::one_line;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

/// The mark that replaces what was cut.
const ELLIPSIS: &str = "…";

/// How many characters of a text are looked at for each column that is to be
/// filled. A grapheme cluster that has more than this is shown cut, which is no
/// loss.
const CHARS_PER_COLUMN: usize = 16;

/// The width of `text` in columns.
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

/// The end of `raw` on one line, of at most `columns` columns. It is for a
/// field that the user types in, which is short, so that its end is in view.
pub(crate) fn tail(raw: &str, columns: usize) -> String {
    let (cells, _) = cells(raw, raw.len());
    let mut used = 0;
    let mut start = cells.len();
    while start > 0 && used + cells[start - 1].1 <= columns {
        start -= 1;
        used += cells[start].1;
    }
    cells[start..]
        .iter()
        .map(|(grapheme, _)| grapheme.as_str())
        .collect()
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
        .map(|grapheme| (grapheme.to_owned(), UnicodeWidthStr::width(grapheme)))
        .collect();
    (cells, more)
}

#[cfg(test)]
mod tests {
    use super::{fit, width, wrap};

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
    fn wrapping_fills_the_lines_and_marks_what_does_not_fit() {
        assert_eq!(wrap("abcdef", 3, 2), ["abc", "def"]);
        assert_eq!(wrap("abcdefg", 3, 2), ["abc", "de…"]);
        assert_eq!(wrap("abc", 3, 2), ["abc"]);
        assert_eq!(wrap("", 3, 2), Vec::<String>::new());
        assert_eq!(wrap("abc", 0, 2), Vec::<String>::new());
        assert_eq!(wrap("abc", 3, 0), Vec::<String>::new());
        assert_eq!(wrap("検索結果", 3, 3), ["検", "索", "結…"]);
    }
}
