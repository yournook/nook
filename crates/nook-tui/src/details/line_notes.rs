//! What a person wrote on the lines of the changes, in the list and below the lines.

use nook_client::text::one_line;
use nook_protocol::line_note::{LineNote, LinePlace, Side};
use nook_protocol::status::TaskDetails;
use nook_protocol::task::Task;
use nook_words::say;

use super::changes::patch_of;
use super::item::{Item, ItemId, Show, Tone};
use super::{Details, Section, TextState, heading, section};
use crate::doc::Pager;
use crate::motion::Mark;
use crate::reader::Source;

/// The open ones are first, in the order of the files.
pub(super) fn notes(details: &TaskDetails) -> Option<Section> {
    let mut notes: Vec<&LineNote> = details.line_notes.iter().collect();
    notes.sort_by_key(|note| (note.is_settled, &note.place));
    let open = notes.iter().filter(|note| !note.is_settled).count();
    let title = heading(heading_of_notes(), Some(open));
    let items: Vec<Item> = notes.into_iter().map(|note| item(details, note)).collect();
    (!items.is_empty()).then(|| section(&title, Tone::Waits, items))
}

fn heading_of_notes() -> &'static str {
    say!("Your notes on lines")
}

pub(crate) fn name_of(place: &LinePlace) -> String {
    let LinePlace { path, line, side } = place;
    let name = format!("{}:{line}", one_line(path));
    match side {
        Side::Old => say!("{name}, removed", name),
        Side::New => name,
    }
}

fn item(details: &TaskDetails, note: &LineNote) -> Item {
    let place = name_of(&note.place);
    let (mark, right) = match (note.is_settled, note.is_gone) {
        (true, _) => (Some((Mark::Still("✓"), Tone::Good)), say!("settled")),
        (false, true) => (None, say!("the line is gone")),
        (false, false) => (None, ""),
    };
    let is_there = !note.is_settled && !note.is_gone;
    let show = if is_there {
        patch_of(details, &note.place.path)
    } else {
        let was_on = say!("It was written on this line:");
        Show::Text(format!("{}\n\n{was_on}\n\n{}", note.text, note.code))
    };
    Item {
        mark,
        right: right.to_owned(),
        title: place.clone(),
        about: Some(place),
        is_dim: note.is_settled,
        place: is_there.then_some((note.place.side, note.place.line)),
        ..Item::new(ItemId::LineNote(note.number), one_line(&note.text), show)
    }
}

impl Details {
    /// The file and the two commits, if the text is what the task changed in it.
    fn shown_file(&self) -> Option<(&str, [&str; 2])> {
        match &self.text.as_ref()?.show {
            Show::Read(Source::File { base, commit, path }) => Some((path, [base, commit])),
            _ => None,
        }
    }

    pub(crate) fn shows_lines(&self) -> bool {
        matches!(self.text(), Some(TextState::Ready(_))) && self.shown_file().is_some()
    }

    /// Below their lines. A note of other commits than the shown ones has another number there.
    pub(crate) fn put_notes(&mut self, overview: &Task) {
        let Some((path, [base, commit])) = self.shown_file() else {
            return;
        };
        let is_here = |note: &&LineNote| {
            let has_it = match note.place.side {
                Side::Old => base,
                Side::New => commit,
            };
            !note.is_gone && !note.is_settled && note.place.path == path && note.commit == has_it
        };
        let notes = overview.line_notes.iter().filter(is_here);
        let notes: Vec<_> = notes
            .map(|note| ((note.place.side, note.place.line), note.text.clone()))
            .collect();
        if let Some(pager) = self.pager() {
            pager.doc.put_notes(&notes);
        }
    }

    /// The one that the person chose for a note, while they choose.
    pub(crate) fn chosen_line(&self) -> Option<LinePlace> {
        let (path, _) = self.shown_file()?;
        let Some(TextState::Ready(pagers)) = self.text() else {
            return None;
        };
        let (side, line) = pagers[0].chosen_place()?;
        Some(LinePlace {
            path: path.to_owned(),
            line,
            side,
        })
    }

    /// The pager while the person chooses a line.
    pub(crate) fn choosing(&mut self) -> Option<&mut Pager> {
        self.chosen_line().and(self.pager())
    }

    /// That of the chosen line, or else of the list.
    pub(crate) fn chosen_line_note<'a>(&self, overview: &'a Task) -> Option<&'a LineNote> {
        if let Some(place) = self.chosen_line() {
            return overview.note_on(&place);
        }
        let ItemId::LineNote(number) = self.current()?.id else {
            return None;
        };
        let mut notes = overview.line_notes.iter();
        notes.find(|note| note.number == number)
    }
}

#[cfg(test)]
mod tests;
