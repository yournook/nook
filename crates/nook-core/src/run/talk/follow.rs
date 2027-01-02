//! Sends a client the conversation as it goes on. Each client reads the record for itself, so the
//! daemon keeps nothing of a conversation that nobody looks at.

use std::path::PathBuf;

use nook_protocol::chat::{ChatNow, Entry};
use nook_protocol::protocol::Response;
use tokio::sync::watch;
use tokio::task::spawn_blocking;
use tokio::time::sleep;

use super::Talk;
use super::entries::{Entries, length};
use super::record::{LOOK_AGAIN, Tail};
use crate::Error;
use crate::run::terminal::Terminal;

/// More than any screen shows at once. A client can ask for fewer.
const LAST_LIMIT: usize = 2000;

/// In bytes.
const MESSAGE_LIMIT: usize = 1 << 18;

#[derive(Debug)]
pub struct Follower {
    terminal: Terminal,
    changes: watch::Receiver<()>,
    read: fn(&[u8]) -> Vec<nook_agent::chat::Noted>,
    last: usize,
    /// `None` until the client was told something of this conversation.
    followed: Option<Followed>,
    now: Option<ChatNow>,
}

#[derive(Debug)]
struct Followed {
    record: Option<PathBuf>,
    tail: Tail,
    entries: Entries,
    has_earlier: bool,
}

impl Follower {
    pub(crate) fn new(terminal: Terminal, last: usize) -> Result<Self, Error> {
        let talk: &Talk = &terminal.talk;
        Ok(Self {
            changes: talk.changes(),
            read: talk.chat().ok_or(Error::NoChat)?.read,
            terminal,
            last: last.clamp(1, LAST_LIMIT),
            followed: None,
            now: None,
        })
    }

    /// `None` once the agent has ended. To cancel this is to follow no more.
    pub(crate) async fn next(&mut self) -> Option<Vec<Response>> {
        loop {
            // Looked at before the record, so that its last lines are still sent.
            let has_ended = self.terminal.has_ended();
            let mut messages = self.read_record().await;
            let now = self.terminal.chat_now();
            if self.now.as_ref() != Some(&now) {
                messages.push(Response::ChatNow(now.clone()));
                self.now = Some(now);
            }
            if !messages.is_empty() {
                return Some(messages);
            }
            if has_ended {
                return None;
            }
            tokio::select! {
                _ = self.changes.changed() => {}
                () = sleep(LOOK_AGAIN) => {}
            }
        }
    }

    async fn read_record(&mut self) -> Vec<Response> {
        let talk = self.terminal.talk.clone();
        let record = spawn_blocking(move || talk.record());
        let record = record.await.expect("looking for a file does not panic");
        let is_known = { self.followed.as_ref() }.is_some_and(|it| it.record == record);
        let mut followed = match self.followed.take() {
            Some(followed) if is_known => followed,
            _ => Followed {
                tail: Tail::new(record.clone().unwrap_or_default()),
                record,
                entries: Entries::new(self.last),
                has_earlier: false,
            },
        };
        let mut is_other = !is_known;
        loop {
            let news = followed.tail.read_new().await;
            if news.is_other {
                is_other = true;
                followed.entries = Entries::new(self.last);
                followed.has_earlier = false;
            }
            followed.has_earlier |= news.is_cut;
            for line in news.lines {
                let noted = (self.read)(line.text.as_deref().unwrap_or(b"too long"));
                for it in noted {
                    followed.entries.add(it);
                }
            }
            if !news.goes_on {
                break;
            }
        }
        let changed = followed.entries.take_changed();
        let messages = match changed {
            None if !is_other => Vec::new(),
            changed => {
                let (mut from, entries) = changed.unwrap_or_default();
                let first = entries.first().map_or(from, |entry| entry.number);
                if first > from {
                    // What the client has does not go on here.
                    (from, followed.has_earlier) = (0, true);
                }
                messages(from, entries, followed.has_earlier)
            }
        };
        self.followed = Some(followed);
        messages
    }
}

/// At least one, which can be empty.
fn messages(from: u64, entries: Vec<Entry>, has_earlier: bool) -> Vec<Response> {
    let mut messages = Vec::new();
    let (mut from, mut part, mut size) = (from, Vec::new(), 0);
    for entry in entries {
        let length = length(&entry);
        if size + length > MESSAGE_LIMIT && !part.is_empty() {
            messages.push(Response::ChatEntries {
                from,
                entries: std::mem::take(&mut part),
                has_earlier,
            });
            (from, size) = (entry.number, 0);
        }
        size += length;
        part.push(entry);
    }
    messages.push(Response::ChatEntries {
        from,
        entries: part,
        has_earlier,
    });
    messages
}

#[cfg(test)]
mod tests;
