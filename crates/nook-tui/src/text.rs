//! Measuring, cutting, wrapping, and comparing text.
//!
//! Everything that a task brings goes through here before it is drawn. It is escaped, so that it
//! cannot change the screen, and cut by grapheme cluster, because a letter of Thai or an emoji
//! family is several code points. Only as much of a text as can be shown is looked at, so that a
//! prompt of a megabyte costs no more than a short one.

use std::ops::Range;

use nook_client::text::one_line;
use unicode_normalization::UnicodeNormalization;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

const ELLIPSIS: &str = "…";

/// How many characters are looked at for each column. A grapheme cluster that has more is shown
/// cut, which is no loss.
const CHARS_PER_COLUMN: usize = 16;

/// The sum over the grapheme clusters, which are drawn one by one. This runs several times for each
/// text of a drawing, so the most usual characters are only counted.
pub(crate) fn width(text: &str) -> usize {
    if text.bytes().all(|byte| matches!(byte, b' '..=b'~')) {
        return text.len();
    }
    text.graphemes(true).map(UnicodeWidthStr::width).sum()
}

/// `raw` on one line. What does not fit is replaced by an ellipsis.
pub(crate) fn fit(raw: &str, columns: usize) -> String {
    let (text, is_cut) = start_of(raw, looked_at(columns));
    if is_cut || width(&text) > columns {
        with_ellipsis(&text, columns)
    } else {
        text
    }
}

/// Like [`fit`], but cut at the beginning, because the end of a path says more.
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

/// If there is more, the last line ends with an ellipsis.
pub(crate) fn wrap(raw: &str, columns: usize, rows: usize) -> Vec<String> {
    let (text, mut is_cut) = start_of(raw, looked_at(columns.saturating_mul(rows)));
    let mut lines: Vec<String> = Vec::new();
    // How wide the last line is. Measuring it again for each grapheme takes long.
    let mut used = 0;
    for grapheme in text.graphemes(true) {
        let more = width(grapheme);
        match lines.last_mut() {
            // Nothing of this width can be shown on a line.
            _ if more > columns => is_cut = true,
            Some(line) if used + more <= columns => {
                line.push_str(grapheme);
                used += more;
            }
            _ => {
                lines.push(grapheme.to_owned());
                used = more;
            }
        }
    }
    limited(lines, columns, rows, is_cut)
}

/// A word that is wider than a line is cut. If there is more, the last line ends with an ellipsis.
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

/// `raw` is one line. Chinese, Japanese, and emoji are broken at any wide character, and a word
/// that is wider than a row is cut. The spaces where a row ends hang after it, beyond `columns` if
/// they do not fit, so that the rows are the whole line. Use [`fit_row`] to draw a row.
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

/// Chinese, Japanese, and emoji are wide and written without spaces. The other wide graphemes are
/// [parts of a word](is_letter_of_a_word).
fn breaks_a_word((grapheme, columns): (&str, usize)) -> bool {
    columns > 1 && !grapheme.starts_with(is_letter_of_a_word)
}

/// However wide it is. The ranges are from `Scripts.txt` and `EastAsianWidth.txt` of Unicode.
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
    // `used` is without the spaces that hang. A row that has only the spaces that indent the line
    // goes on.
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

/// The row of [`word_rows`] without what hangs beyond `columns`.
pub(crate) fn fit_row(row: &str, columns: usize) -> String {
    let mut used = 0;
    let shown = row.graphemes(true).take_while(|grapheme| {
        used += width(grapheme);
        used <= columns
    });
    shown.collect()
}

/// If there is more, the last row ends with an ellipsis.
pub(crate) fn wrap_between_words(raw: &str, columns: usize, rows: usize) -> Vec<String> {
    let all = word_rows(raw, columns).into_iter();
    let all = all.map(|row| fit_row(&row, columns)).collect();
    limited(all, columns, rows, false)
}

/// The last one ends with an ellipsis if there are more, or if the lines themselves `are_cut`.
fn limited(mut lines: Vec<String>, columns: usize, rows: usize, are_cut: bool) -> Vec<String> {
    let is_cut = are_cut || lines.len() > rows;
    lines.truncate(rows);
    if is_cut && let Some(last) = lines.last_mut() {
        *last = with_ellipsis(last, columns);
    }
    lines
}

fn with_ellipsis(line: &str, columns: usize) -> String {
    let room = columns.checked_sub(width(ELLIPSIS));
    room.map_or(String::new(), |room| fit_row(line, room) + ELLIPSIS)
}

/// With a capital letter, whatever marks go before it. A text stays as it is if its first word is a
/// name, which has a character that no word has, as in `test:`, `config.toml`, or `refs/heads/x`.
/// The product is always `nook`.
pub(crate) fn sentence(said: &str) -> String {
    let mut words = said.split_whitespace();
    let first = words.find(|word| word.contains(char::is_alphanumeric));
    let is_word = |word: &&str| {
        word.starts_with(char::is_alphabetic)
            && word
                .chars()
                .all(|it| it.is_alphabetic() || matches!(it, '\'' | ','))
            && !word.starts_with("nook")
    };
    let Some(at) = first.filter(is_word).and_then(|word| said.find(word)) else {
        return said.to_owned();
    };
    let (before, word) = said.split_at(at);
    let mut rest = word.chars();
    let capital = rest.next().map(|first| first.to_ascii_uppercase());
    let capital = capital.map_or_else(String::new, String::from);
    format!("{before}{capital}{}", rest.as_str())
}

fn looked_at(columns: usize) -> usize {
    columns.saturating_add(1).saturating_mul(CHARS_PER_COLUMN)
}

fn start_of(raw: &str, characters: usize) -> (String, bool) {
    let end = raw.char_indices().nth(characters);
    let start = end.map_or(raw, |(end, _)| &raw[..end]);
    (one_line(start), end.is_some())
}

/// The same for both cases, for full and half width, and for a letter and its accent in one code
/// point or in two.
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
mod tests;
