//! What is known of a conversation at one moment, and what is next. It has no thread and no clock.

use std::collections::VecDeque;
use std::time::Instant;

use nook_protocol::project::ProjectName;
use nook_protocol::terminal::TerminalSize;

use super::{
    AGAIN_AFTER, CAUGHT_UP_AFTER, ENTER_AFTER, LEAVES_AFTER, LOOK_AGAIN, PICTURE, Phase,
    SHOWN_AFTER, STEADY_AFTER, Typed,
};
use crate::clean::sentence;
use crate::session::{OnItsWay, Session, Shown};
use crate::terminal::keys::Modifiers;
use crate::terminal::{Terminal, Viewed};

pub(super) struct Waiting {
    at: Instant,
    pub(super) bytes: Vec<u8>,
    typed: Option<Typed>,
}

pub(super) struct Visit {
    pub(super) session: Session,
    /// What the daemon was told.
    pub(super) size: TerminalSize,
}

pub(super) struct CatchingUp {
    since: Instant,
    last: Instant,
}

#[expect(
    clippy::struct_excessive_bools,
    reason = "each is about something else"
)]
pub(super) struct State {
    pub(super) phase: Phase,
    pub(super) is_closed: bool,
    /// The app is in front.
    pub(super) is_here: bool,
    pub(super) left_at: Instant,
    pub(super) room: Option<TerminalSize>,
    pub(super) room_since: Instant,
    pub(super) terminal: Terminal,
    pub(super) viewed: Viewed,
    pub(super) visit: Option<Visit>,
    /// Another one for each way that was tried, so that nothing of an earlier one is heard.
    pub(super) number: u64,
    pub(super) is_connecting: bool,
    pub(super) try_at: Instant,
    /// Why there is no way to the agent.
    pub(super) lost: Option<String>,
    /// Why it did not begin.
    pub(super) failure: Option<String>,
    /// Why nobody can go on with it: the project or the group of the lead is gone.
    pub(super) gone: Option<String>,
    pub(super) name: String,
    pub(super) started_with: Option<Vec<ProjectName>>,
    pub(super) waiting: VecDeque<Waiting>,
    pub(super) on_its_way: Vec<(Typed, OnItsWay)>,
    pub(super) unsure: Vec<Typed>,
    /// The next size is the first one of a connection, and everything that was printed follows.
    pub(super) begins_anew: bool,
    pub(super) catching_up: Option<CatchingUp>,
    pub(super) is_new: bool,
    pub(super) told_at: Instant,
    /// Bytes that came after the last picture.
    pub(super) unseen: usize,
}

impl State {
    pub(super) fn new(now: Instant) -> Self {
        Self {
            phase: Phase::Starting,
            is_closed: false,
            is_here: true,
            left_at: now,
            room: None,
            room_since: now,
            terminal: Terminal::default(),
            viewed: Viewed::default(),
            visit: None,
            number: 0,
            is_connecting: false,
            try_at: now,
            lost: None,
            failure: None,
            gone: None,
            name: String::new(),
            started_with: None,
            waiting: VecDeque::new(),
            on_its_way: Vec::new(),
            unsure: Vec::new(),
            begins_anew: false,
            catching_up: None,
            is_new: false,
            told_at: now,
            unseen: 0,
        }
    }

    pub(super) fn can_type(&self) -> bool {
        // Before the first size, the program is not there.
        self.visit.is_some() && self.is_here && self.phase == Phase::Open
    }

    pub(super) fn put(&mut self, at: Instant, bytes: Vec<u8>, typed: Option<Typed>) {
        // Nothing overtakes what was typed before it.
        let at = self.waiting.back().map_or(at, |last| last.at.max(at));
        self.waiting.push_back(Waiting { at, bytes, typed });
    }

    /// Does what it is time for, and returns when to look again.
    pub(super) fn go_on(&mut self, now: Instant) -> Option<Instant> {
        let mut next: Option<Instant> = None;
        let mut wake = |at: Instant| next = Some(next.map_or(at, |next| next.min(at)));
        if let Some(visit) = &mut self.visit {
            if let Some(room) = self.room.filter(|room| *room != visit.size && self.is_here) {
                let at = self.room_since + STEADY_AFTER;
                if at <= now {
                    visit.session.resize(room);
                    visit.size = room;
                } else {
                    wake(at);
                }
            }
            while let Some(first) = self.waiting.pop_front_if(|first| first.at <= now) {
                let sent = visit.session.send(&first.bytes);
                self.on_its_way
                    .extend(first.typed.map(|typed| (typed, sent)));
            }
            if let Some(first) = self.waiting.front() {
                wake(first.at);
            }
            let session = &visit.session;
            self.on_its_way
                .retain_mut(|(_, sent)| !session.has_arrived(sent));
            if !self.on_its_way.is_empty() {
                wake(now + LOOK_AGAIN);
            }
            if !self.is_here {
                let is_empty = self.waiting.is_empty() && self.on_its_way.is_empty();
                let at = self.left_at + LEAVES_AFTER;
                if is_empty || at <= now {
                    self.hang_up();
                } else {
                    wake(at);
                }
            }
        }
        if let Some(catching_up) = &self.catching_up {
            let at = (catching_up.last + CAUGHT_UP_AFTER).min(catching_up.since + SHOWN_AFTER);
            if at <= now {
                self.catching_up = None;
                self.is_new = true;
            } else {
                wake(at);
            }
        }
        if self.is_new {
            wake(self.told_at + PICTURE);
        }
        next
    }

    /// The agent goes on.
    pub(super) fn hang_up(&mut self) {
        self.number += 1;
        self.is_connecting = false;
        if let Some(visit) = self.visit.take() {
            let sent = std::mem::take(&mut self.on_its_way).into_iter();
            let missed = sent.filter_map(|(typed, mut sent)| {
                (!visit.session.has_arrived(&mut sent)).then_some(typed)
            });
            self.unsure.extend(missed);
        }
        let waiting = self.waiting.drain(..);
        self.unsure.extend(waiting.filter_map(|it| it.typed));
        self.is_new = true;
    }

    pub(super) fn end(&mut self) {
        self.hang_up();
        (self.phase, self.lost) = (Phase::Ended, None);
    }

    pub(super) fn lose(&mut self, why: String, now: Instant) {
        self.hang_up();
        // A lead also goes away with its group.
        if self.phase != Phase::Ended {
            self.lost = Some(why);
            self.try_at = now + AGAIN_AFTER;
        }
    }

    pub(super) fn hear(&mut self, shown: Shown, now: Instant) {
        match shown {
            Shown::Output(bytes) => {
                self.terminal.print(&bytes);
                self.unseen += bytes.len();
                if let Some(catching_up) = &mut self.catching_up {
                    catching_up.last = now;
                }
            }
            Shown::Resized(size) => {
                self.lost = None;
                if std::mem::take(&mut self.begins_anew) {
                    self.terminal = Terminal::default();
                    self.catching_up = Some(CatchingUp {
                        since: now,
                        last: now,
                    });
                }
                self.terminal.set_size(size);
                if self.phase == Phase::Starting {
                    self.phase = Phase::Open;
                }
            }
            Shown::Ended => self.end(),
            Shown::Lost(why) => self.lose(sentence(&why), now),
        }
        self.is_new = true;
    }

    /// Returns which connection it is, and whether the program may have to be started.
    pub(super) fn begin(&mut self) -> (u64, bool) {
        self.number += 1;
        (self.is_connecting, self.begins_anew) = (true, true);
        (self.number, self.phase == Phase::Starting)
    }

    pub(super) fn may_connect(&self) -> bool {
        self.is_here && self.visit.is_none() && self.room.is_some() && self.phase != Phase::Ended
    }

    pub(super) fn send_text(&mut self, text: &str, now: Instant) -> bool {
        if !self.can_type() || text.is_empty() {
            return false;
        }
        let bytes = self.terminal.paste(text);
        self.put(now, bytes, None);
        let typed = Typed::Text(text.to_owned());
        self.put(now + ENTER_AFTER, b"\r".to_vec(), Some(typed));
        true
    }

    pub(super) fn send_key(&mut self, name: &str, modifiers: Modifiers, now: Instant) -> bool {
        let bytes = self.terminal.key(name, modifiers);
        let bytes = bytes.unwrap_or_else(|| name.as_bytes().to_vec());
        let typed = match modifiers {
            Modifiers { control: true, .. } => format!("ctrl+{name}"),
            Modifiers { shift: true, .. } => format!("shift+{name}"),
            _ => name.to_owned(),
        };
        let can_type = self.can_type();
        if can_type {
            self.put(now, bytes, Some(Typed::Key(typed)));
        }
        can_type
    }
}
