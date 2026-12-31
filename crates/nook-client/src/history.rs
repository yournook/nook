//! The text of the history of a task, the same on the command line and in the terminal UI.

use nook_protocol::task::TaskId;
use nook_protocol::timeline::Timeline;
use unicode_width::UnicodeWidthStr as _;

use crate::clock::Now;
use crate::text::one_line;

/// The columns before the sign: a time of day, and a gap.
const TIME: usize = 7;

/// The columns before the reason: those of the time, the sign, the word, and its gaps.
const REASON: usize = 21;

/// The place that the text has.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Room {
    /// Lines are broken between words to fit in it, and nothing is cut. `None` breaks none.
    pub columns: Option<usize>,
    /// Whether the reason of an entry is on a line of its own.
    pub is_narrow: bool,
}

/// One line of the text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    /// Which entry it belongs to, or comes before, counting from the very first one, also if that
    /// is not shown. So it names the same entry once the history has more of them.
    pub entry: usize,
    pub part: Part,
    /// How many columns are before its reason, or before what the agent was told. Who breaks the
    /// line goes on below that.
    pub indent: usize,
    pub text: String,
}

/// What a line is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    /// A day, or a word about the whole history.
    Heading,
    /// The entry with this sign.
    Entry(char),
    /// What the agent was told.
    Told,
}

/// The `history` of the task `id`.
#[must_use]
pub fn of_task(id: TaskId, history: &Timeline, now: Now<'_>, room: Room) -> Vec<Line> {
    let left_out = history.left_out;
    let mut lines = Vec::new();
    let mut add = |entry, part, indent, texts: Vec<String>| {
        lines.extend(texts.into_iter().map(|text| Line {
            entry,
            part,
            indent,
            text,
        }));
    };
    let mut last_day = now.day_and_time(now.at).map(|(day, _)| day);
    let entries = (left_out..).zip(&history.entries);
    if history.entries.is_empty() {
        let nothing = format!("task {id} has never stopped");
        add(0, Part::Heading, 0, vec![nothing]);
    }
    if left_out > 0 {
        let text = format!("older entries that are not shown: {left_out}");
        add(left_out, Part::Heading, 0, vec![text]);
    }
    for (number, entry) in entries {
        let (day, time) = now.day_and_time(entry.at).unzip();
        if day != last_day {
            let text = day.clone();
            let text = text.unwrap_or_else(|| "on an unknown day".to_owned());
            add(number, Part::Heading, 0, vec![text]);
            last_day = day;
        }
        let time = time.unwrap_or_else(|| "--:--".to_owned());
        let begin = format!("{time}  {} {}", entry.what.sign(), entry.what.word());
        let part = Part::Entry(entry.what.sign());
        match entry.reason.as_deref() {
            None => add(number, part, 0, vec![begin]),
            Some(reason) if room.is_narrow => {
                add(number, part, 0, vec![begin]);
                let begin = " ".repeat(TIME);
                add(number, part, TIME, broken(&begin, reason, room.columns));
            }
            Some(reason) => {
                let begin = format!("{begin:<REASON$}");
                add(number, part, REASON, broken(&begin, reason, room.columns));
            }
        }
        if let Some(told) = &entry.told {
            let begin = format!("{}told: ", " ".repeat(TIME));
            let texts = broken(&begin, told, room.columns);
            add(number, Part::Told, begin.width(), texts);
        }
    }
    lines
}

/// `text` after `begin`, broken between words where a line gets wider than `columns`. The lines
/// after the first one begin below the text. A longer word stays whole.
fn broken(begin: &str, text: &str, columns: Option<usize>) -> Vec<String> {
    let mut lines = Vec::new();
    let mut line = begin.to_owned();
    let mut is_empty = true;
    for word in one_line(text).split(' ') {
        let is_too_wide = columns.is_some_and(|columns| line.width() + 1 + word.width() > columns);
        if !is_empty && is_too_wide {
            lines.push(line);
            line = " ".repeat(begin.width());
        } else if !is_empty {
            line.push(' ');
        }
        line.push_str(word);
        is_empty = false;
    }
    lines.push(line);
    lines
}

#[cfg(test)]
mod tests;
