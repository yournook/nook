//! Every stop and start of a task, near the end of its details.
//!
//! The number in the heading comes with the results, which count the stops while they read the
//! events anyway. The history itself can be long, so it is read only while its item is chosen, and
//! again after each event of the task. An older daemon does not count them, so there is no heading.

use std::mem;

use nook_client::clock::Now;
use nook_client::history::{Part, Room, of_task};
use nook_core::timeline::Timeline;

use super::{Details, Item, ItemId, Section, Show, TextState, Tone};
use crate::doc::{Breaks, Doc, Kind, LineKind, Pager};
use crate::reader::Source;

/// Up to this width of the text, the reason of an entry is on a line of its own. A terminal with 60
/// columns has 52 for it.
const NARROW: usize = 52;

/// The heading and its item, if the task has stopped or if a lead added it by itself, `is_added`.
pub(super) fn section(stops: u32, is_added: bool) -> Option<Section> {
    let said = match stops {
        0 if is_added => "added by the lead".to_owned(),
        0 => return None,
        1 => "stopped 1 time".to_owned(),
        _ => format!("stopped {stops} times"),
    };
    let show = Show::Read(Source::History);
    let item = Item::new(ItemId::History, "every stop and start", show);
    let title = format!("history  {said}");
    Some(super::section(&title, Tone::Busy, vec![item]))
}

/// What was read last.
#[derive(Debug)]
#[cfg_attr(test, derive(Clone))]
pub(super) struct History {
    timeline: Timeline,
    /// Why it could not be read again since.
    failure: Option<String>,
    /// Whether its text was made for a narrow place, and on which day, unless there is a newer
    /// history.
    made_for: Option<(bool, Option<String>)>,
    /// The entry of each line of its text.
    entries: Vec<usize>,
}

/// What a line looks like.
fn kind(part: Part) -> LineKind {
    match part {
        Part::Heading | Part::Told => LineKind::Quiet,
        Part::Entry('✗') => LineKind::Failure,
        Part::Entry('‖' | '?' | '!') => LineKind::Waits,
        Part::Entry(_) => LineKind::Plain,
    }
}

/// The line after a change that shows what `line` did before, if each has the entries of its lines.
fn moved(before: &[usize], after: &[usize], line: usize) -> usize {
    let entry = before[line];
    let first = |entries: &[usize]| entries.partition_point(|&other| other < entry);
    let from = first(after);
    let same = after[from..].iter().take_while(|&&other| other == entry);
    // Its reason can take fewer lines now.
    from + (line - first(before)).min(same.count().saturating_sub(1))
}

impl Details {
    /// Takes in the history, or why it could not be read. An answer for something that was chosen
    /// before has another number.
    pub(crate) fn take_history(&mut self, reading: u64, read: Result<Timeline, String>) {
        let Some(text) = self.text.as_mut().filter(|text| text.id == reading) else {
            return;
        };
        match (read, &mut text.history) {
            (Ok(timeline), Some(history)) => {
                history.failure = None;
                if history.timeline != timeline {
                    history.timeline = timeline;
                    history.made_for = None;
                }
            }
            (Ok(timeline), history) => {
                *history = Some(History {
                    timeline,
                    failure: None,
                    made_for: None,
                    entries: Vec::new(),
                });
            }
            // The one from before is still true, only not complete.
            (Err(error), Some(history)) => history.failure = Some(error),
            (Err(error), None) => text.state = TextState::Failed(error),
        }
    }

    /// Makes the text of the history for so many `columns`, if it is chosen and was read. The user
    /// stays at the entry where they were, or at the end.
    pub(crate) fn lay_out_history(&mut self, columns: usize, now: Now<'_>) {
        let Some(text) = &mut self.text else { return };
        let Some(history) = &mut text.history else {
            return;
        };
        let today = now.day_and_time(now.at).map(|(day, _)| day);
        let is_narrow = columns <= NARROW;
        let place = Some((is_narrow, today));
        if history.made_for == place {
            return;
        }
        history.made_for = place;
        // The text breaks its lines itself, so that a break is not found and not copied.
        let room = Room {
            columns: None,
            is_narrow,
        };
        let lines = of_task(self.task, &history.timeline, now, room);
        let mut doc = Doc::new(Kind::Styled).broken(Breaks::BetweenWords);
        for line in &lines {
            doc.add_hanging(kind(line.part), line.indent, &line.text);
        }
        let entries = lines.iter().map(|line| line.entry).collect();
        let before = mem::replace(&mut history.entries, entries);
        match &mut text.state {
            TextState::Ready(pagers) if pagers[0].shows_its_end() => {
                pagers[0].replace(doc);
                pagers[0].go_to_end();
            }
            TextState::Ready(pagers) => {
                pagers[0].replace_and_move(doc, |line| moved(&before, &history.entries, line));
            }
            TextState::Reading | TextState::Failed(_) => {
                let none = Pager::new(Doc::new(Kind::Plain), false);
                text.state = TextState::Ready(Box::new([Pager::new(doc, true), none]));
            }
        }
    }

    /// That what is shown can lack the last entries, and why.
    pub(super) fn is_old_history(&self) -> Option<String> {
        let failure = self.text.as_ref()?.history.as_ref()?.failure.as_ref()?;
        Some(format!("The last entries can be missing: {failure}"))
    }
}

#[cfg(test)]
mod tests;
