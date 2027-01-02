//! Makes of the lines of a record what the chat shows.

use std::collections::HashMap;
use std::mem;
use std::time::SystemTime;

use nook_agent::chat::{Called, Noted};
use nook_protocol::chat::{CallEnd, Done, Entry, EntryKind};
use nook_protocol::protocol::MAX_LINE_BYTES;

/// In bytes. A person reads no longer text in a chat, and it has to fit into a message.
const TEXT_LIMIT: usize = 100_000;

const OPERATIONS_LIMIT: usize = 100;

/// A message has more in it than its entries.
const ENTRY_LIMIT: usize = MAX_LINE_BYTES / 2;

#[derive(Debug)]
pub(super) struct Entries {
    /// Only the newest `last`.
    all: Vec<Entry>,
    last: usize,
    next: u64,
    /// What has not ended, with its ID.
    calls: HashMap<String, Waits>,
    /// The first one that is new or has changed.
    changed_from: Option<u64>,
}

#[derive(Debug)]
enum Waits {
    Operation {
        entry: u64,
        place: usize,
    },
    Question {
        at: Option<SystemTime>,
        texts: Vec<String>,
    },
    Plan {
        at: Option<SystemTime>,
        text: String,
    },
}

impl Entries {
    pub(super) fn new(last: usize) -> Self {
        Self {
            all: Vec::new(),
            last,
            next: 0,
            calls: HashMap::new(),
            changed_from: None,
        }
    }

    pub(super) fn add(&mut self, noted: Noted) {
        match noted {
            Noted::Person { at, text } => self.push(at, EntryKind::Person { text }),
            Noted::Agent { at, text } => self.push(at, EntryKind::Agent { text }),
            Noted::Unknown { at } => {
                let last = self.all.last().map(|entry| &entry.what);
                if last != Some(&EntryKind::NotShown) {
                    self.push(at, EntryKind::NotShown);
                }
            }
            Noted::Calls { at, id, call } => {
                let waits = match call.what {
                    Called::Operation(operation) => {
                        let operation = operation.to_keep();
                        self.does(
                            at,
                            Done {
                                operation,
                                end: None,
                            },
                        )
                    }
                    Called::Question { texts } => Waits::Question { at, texts },
                    Called::Plan { text } => Waits::Plan { at, text },
                };
                self.calls.insert(id, waits);
            }
            Noted::Ends {
                id, end, answers, ..
            } => match self.calls.remove(&id) {
                Some(Waits::Operation { entry, place }) => self.ended(entry, place, end),
                Some(Waits::Question { at, texts }) => {
                    for question in texts {
                        let answer = answers.iter().find(|(to, _)| *to == question);
                        let answer = answer.map(|(_, answer)| answer.clone());
                        self.push(at, EntryKind::Answered { question, answer });
                    }
                }
                Some(Waits::Plan { at, text }) => {
                    let is_approved = end == CallEnd::Succeeded;
                    // The person never saw a plan that failed.
                    if end != CallEnd::Failed {
                        self.push(at, EntryKind::Planned { text, is_approved });
                    }
                }
                None => {}
            },
            Noted::Begins { .. } => {}
        }
    }

    /// Returns where the operation is.
    fn does(&mut self, at: Option<SystemTime>, done: Done) -> Waits {
        if let Some(entry) = self.all.last_mut()
            && let EntryKind::Did { operations } = &mut entry.what
            && operations.len() < OPERATIONS_LIMIT
        {
            operations.push(done);
            let (entry, place) = (entry.number, operations.len() - 1);
            self.touch(entry);
            return Waits::Operation { entry, place };
        }
        let entry = self.next;
        let operations = vec![done];
        self.push(at, EntryKind::Did { operations });
        Waits::Operation { entry, place: 0 }
    }

    fn ended(&mut self, entry: u64, place: usize, end: CallEnd) {
        // It can be too old to be kept.
        if let Some(Entry {
            what: EntryKind::Did { operations },
            ..
        }) = self.all.iter_mut().rfind(|it| it.number == entry)
        {
            operations[place].end = Some(end);
            self.touch(entry);
        }
    }

    fn push(&mut self, at: Option<SystemTime>, mut what: EntryKind) {
        let is_cut = match &mut what {
            EntryKind::Person { text }
            | EntryKind::Agent { text }
            | EntryKind::Planned { text, .. }
            | EntryKind::Answered { question: text, .. } => cut(text),
            EntryKind::Did { .. } | EntryKind::NotShown => false,
        };
        let number = self.next;
        self.next += 1;
        self.all.push(Entry { number, at, what });
        self.touch(number);
        if is_cut {
            self.push(at, EntryKind::NotShown);
        }
        if self.all.len() > 2 * self.last {
            self.trim();
        }
    }

    fn trim(&mut self) {
        let old = self.all.len().saturating_sub(self.last);
        self.all.drain(..old);
    }

    fn touch(&mut self, number: u64) {
        let from = self.changed_from.unwrap_or(number);
        self.changed_from = Some(from.min(number));
    }

    /// What is new or has changed since the last time, with the number of the first one. That can be
    /// too old to be kept. Then the first entry has a greater number, and some are missing.
    pub(super) fn take_changed(&mut self) -> Option<(u64, Vec<Entry>)> {
        let from = mem::take(&mut self.changed_from)?;
        self.trim();
        let changed = self.all.iter().filter(|entry| entry.number >= from);
        let changed = changed.map(|entry| {
            let is_too_long = length(entry) > ENTRY_LIMIT;
            let what = if is_too_long {
                EntryKind::NotShown
            } else {
                entry.what.clone()
            };
            Entry { what, ..*entry }
        });
        Some((from, changed.collect()))
    }
}

/// In bytes, as a message has it.
pub(super) fn length(entry: &Entry) -> usize {
    serde_json::to_vec(entry).map_or(usize::MAX, |json| json.len())
}

/// Returns whether it was too long.
fn cut(text: &mut String) -> bool {
    let end = text.floor_char_boundary(TEXT_LIMIT);
    let is_cut = end < text.len();
    text.truncate(end);
    is_cut
}

#[cfg(test)]
mod tests;
