use serde::{Deserialize, Serialize};

use super::{LineNote, LinePlace};
#[cfg(doc)]
use crate::event::Event;
use crate::task::Task;

/// The data of [`Event::LineNoted`]. It takes the place of the note that is on the line already.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LineNoted {
    #[serde(flatten)]
    pub place: LinePlace,
    /// What the line says.
    pub code: String,
    /// The commit that has the line.
    pub commit: String,
    /// Empty if the note is removed.
    pub text: String,
}

/// The data of [`Event::LineNoteSettled`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LineNoteSettled {
    /// As in [`LineNote::number`].
    pub number: u64,
    /// `false` if the note is open again.
    pub settled: bool,
}

/// The data of [`Event::LineNotesFollowed`], recorded with the commit of a run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LineNotesFollowed {
    pub lines: Vec<FollowedLine>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FollowedLine {
    /// As in [`LineNote::number`].
    pub number: u64,
    /// `None` if the changes do not have the line anymore.
    pub now: Option<LineNow>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LineNow {
    /// From 1.
    pub line: u32,
    pub commit: String,
}

impl Task {
    pub(crate) fn note_line(&mut self, number: u64, noted: &LineNoted) {
        let found = self.note_on(&noted.place).map(|note| note.number);
        if noted.text.is_empty() {
            self.line_notes.retain(|note| Some(note.number) != found);
            return;
        }
        let run = self.runs;
        if let Some(note) = { self.line_notes.iter_mut() }.find(|it| Some(it.number) == found) {
            note.text.clone_from(&noted.text);
            note.run = run;
            return;
        }
        self.line_notes.push(LineNote {
            number,
            place: noted.place.clone(),
            code: noted.code.clone(),
            commit: noted.commit.clone(),
            run,
            text: noted.text.clone(),
            is_settled: false,
            is_gone: false,
        });
    }

    pub(crate) fn settle_note(&mut self, change: &LineNoteSettled) {
        for note in &mut self.line_notes {
            if note.number == change.number {
                note.is_settled = change.settled;
            }
        }
    }

    pub(crate) fn follow_lines(&mut self, followed: &LineNotesFollowed) {
        for note in &mut self.line_notes {
            let Some(line) = { followed.lines.iter() }.find(|it| it.number == note.number) else {
                continue;
            };
            note.is_gone = line.now.is_none();
            if let Some(now) = &line.now {
                note.place.line = now.line;
                note.commit.clone_from(&now.commit);
            }
        }
    }
}

#[cfg(any(test, feature = "samples"))]
pub mod samples {
    use super::{FollowedLine, LineNoteSettled, LineNoted, LineNotesFollowed, LineNow};
    use crate::event::Event;
    use crate::line_note::{LineNote, LinePlace, Side};
    use crate::protocol::Response;
    use crate::protocol::samples::sample_recorded;

    #[must_use]
    pub fn sample_notes() -> Vec<LineNote> {
        vec![LineNote {
            number: 80,
            place: LinePlace {
                path: "src/lib.rs".to_owned(),
                line: 12,
                side: Side::New,
            },
            code: "    let a = 1;".to_owned(),
            commit: "c0ffee".to_owned(),
            run: 2,
            text: "Name it.".to_owned(),
            is_settled: false,
            is_gone: false,
        }]
    }

    #[must_use]
    pub fn all() -> Vec<Response> {
        let noted = |side, text: &str| {
            Event::LineNoted(LineNoted {
                place: LinePlace {
                    path: "src/lib.rs".to_owned(),
                    line: 12,
                    side,
                },
                code: "    let a = 1;".to_owned(),
                commit: "c0ffee".to_owned(),
                text: text.to_owned(),
            })
        };
        let now = Some(LineNow {
            line: 14,
            commit: "c0ffee2".to_owned(),
        });
        let lines = vec![
            FollowedLine { number: 80, now },
            FollowedLine {
                number: 81,
                now: None,
            },
        ];
        vec![
            sample_recorded(80, noted(Side::New, "Name it.")),
            sample_recorded(81, noted(Side::Old, "")),
            sample_recorded(
                82,
                Event::LineNoteSettled(LineNoteSettled {
                    number: 80,
                    settled: true,
                }),
            ),
            sample_recorded(83, Event::LineNotesFollowed(LineNotesFollowed { lines })),
        ]
    }
}
