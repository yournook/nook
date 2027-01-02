//! What is known of a conversation at one moment, and what is next. It has no thread and no clock.

use std::time::Instant;

use nook_protocol::project::ProjectName;
use nook_protocol::terminal::{TerminalSize, is_farewell};

use super::{
    AGAIN_AFTER, Direct, LAST_MOMENT, LEAVES_AFTER, LONGEST_PAUSE, LOOK_AGAIN, PICTURE, Phase,
    STEADY_AFTER, Texts, Typed,
};
use crate::clean::sentence;
use crate::session::{OnItsWay, Session, Shown};
use crate::terminal::Terminal;
use crate::terminal::keys::Modifiers;

pub(super) struct Visit {
    pub(super) session: Session,
    /// What the daemon was told.
    pub(super) size: TerminalSize,
}

/// Everything that was printed comes again after each connection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Replay {
    /// The terminal is the one from before.
    Expected,
    Runs,
    /// The terminal is that of the agent now.
    Over,
}

#[expect(
    clippy::struct_excessive_bools,
    reason = "each is about something else"
)]
pub(super) struct State {
    pub(super) phase: Phase,
    /// The person has left for good. It is closed once nothing is on its way anymore.
    pub(super) closes: bool,
    pub(super) is_closed: bool,
    /// The app is in front.
    pub(super) is_here: bool,
    pub(super) left_at: Instant,
    pub(super) room: Option<TerminalSize>,
    pub(super) room_since: Instant,
    pub(super) terminal: Terminal,
    pub(super) visit: Option<Visit>,
    /// Another one for each way that was tried, so that nothing of an earlier one is heard.
    pub(super) number: u64,
    pub(super) is_connecting: bool,
    pub(super) try_at: Instant,
    /// How often no way was found since the last one.
    tries: u32,
    /// Why there is no way to the agent.
    pub(super) lost: Option<String>,
    /// Why it did not begin.
    pub(super) failure: Option<String>,
    /// Why nobody can go on with it: the project or the group of the lead is gone.
    pub(super) gone: Option<String>,
    pub(super) name: String,
    pub(super) started_with: Option<Vec<ProjectName>>,
    pub(super) on_its_way: Vec<(Typed, OnItsWay)>,
    /// The daemon has them, but an agent that ends may not have read them anymore.
    pub(super) arrived: Vec<(String, Instant)>,
    pub(super) unsure: Vec<Typed>,
    texts: Box<dyn Texts>,
    pub(super) replay: Replay,
    pub(super) is_new: bool,
    pub(super) told_at: Instant,
    /// Bytes that came after the last picture.
    pub(super) unseen: usize,
}

impl State {
    pub(super) fn new(texts: Box<dyn Texts>, now: Instant) -> Self {
        Self {
            phase: Phase::Starting,
            closes: false,
            is_closed: false,
            is_here: true,
            left_at: now,
            room: None,
            room_since: now,
            terminal: Terminal::default(),
            visit: None,
            number: 0,
            is_connecting: false,
            try_at: now,
            tries: 0,
            lost: None,
            failure: None,
            gone: None,
            name: String::new(),
            started_with: None,
            on_its_way: Vec::new(),
            arrived: Vec::new(),
            unsure: texts.all().into_iter().map(Typed::Text).collect(),
            texts,
            replay: Replay::Expected,
            is_new: false,
            told_at: now,
            unseen: 0,
        }
    }

    /// Only at the picture of now, because what the person types is an answer to what they see.
    pub(super) fn can_type(&self) -> bool {
        self.visit.is_some()
            && self.is_here
            && self.phase == Phase::Open
            && self.replay == Replay::Over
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
            let session = &visit.session;
            let (mut arrived, texts) = (Vec::new(), &self.texts);
            self.on_its_way.retain_mut(|(typed, sent)| {
                let has_arrived = session.has_arrived(sent);
                if let Typed::Text(text) = typed
                    && has_arrived
                {
                    texts.arrived(text);
                    arrived.push((std::mem::take(text), now));
                }
                !has_arrived
            });
            self.arrived.retain(|(_, at)| *at + LAST_MOMENT > now);
            self.arrived.append(&mut arrived);
            if !self.on_its_way.is_empty() {
                wake(now + LOOK_AGAIN);
            }
            if !self.is_here {
                let at = self.left_at + LEAVES_AFTER;
                if self.on_its_way.is_empty() || at <= now {
                    self.hang_up();
                } else {
                    wake(at);
                }
            }
        }
        self.is_closed = self.closes && self.visit.is_none();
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
            for (typed, mut sent) in std::mem::take(&mut self.on_its_way) {
                if !visit.session.has_arrived(&mut sent) {
                    self.unsure.push(typed);
                } else if let Typed::Text(text) = typed {
                    self.texts.arrived(&text);
                }
            }
        }
        self.is_new = true;
    }

    pub(super) fn end(&mut self) {
        self.hang_up();
        (self.phase, self.lost) = (Phase::Ended, None);
    }

    /// The agent has ended by itself.
    fn has_ended(&mut self, now: Instant) {
        let mut last = Vec::new();
        for (text, at) in std::mem::take(&mut self.arrived) {
            if at + LAST_MOMENT > now {
                self.texts.sent(&text);
                last.push(Typed::Text(text));
            }
        }
        last.extend(self.on_its_way.drain(..).map(|(typed, _)| typed));
        for typed in last {
            match typed {
                // It was read, because it ended the agent.
                Typed::Text(text) if is_farewell(text.as_bytes()) => self.texts.arrived(&text),
                typed => self.unsure.push(typed),
            }
        }
        self.end();
    }

    pub(super) fn lose(&mut self, why: String, now: Instant) {
        self.hang_up();
        // A lead also goes away with its group.
        if self.phase != Phase::Ended {
            self.lost = Some(why);
            self.try_at = now + LONGEST_PAUSE.min(AGAIN_AFTER * 2_u32.pow(self.tries.min(10)));
            self.tries += 1;
        }
    }

    /// The daemon is there, and says that there is nobody to talk with.
    pub(super) fn refuse(&mut self, why: String) {
        // Of a program that was there, this only says that it has ended.
        self.failure = (self.phase == Phase::Starting).then_some(why);
        self.end();
    }

    /// Now, and not after the pause for the last failure.
    pub(super) fn try_now(&mut self, now: Instant) {
        (self.try_at, self.tries) = (now, 0);
    }

    pub(super) fn hear(&mut self, shown: Shown, now: Instant) {
        match shown {
            Shown::Output(bytes) => {
                self.terminal.print(&bytes);
                if self.replay == Replay::Runs {
                    // Nobody sees it on the way.
                    return;
                }
                self.unseen += bytes.len();
            }
            Shown::Resized(size) => {
                self.lost = None;
                if self.replay == Replay::Expected {
                    self.terminal = Terminal::default();
                    self.replay = Replay::Runs;
                }
                self.terminal.set_size(size);
                if self.phase == Phase::Starting {
                    self.phase = Phase::Open;
                }
            }
            Shown::CaughtUp => (self.replay, self.tries) = (Replay::Over, 0),
            Shown::Ended => self.has_ended(now),
            Shown::Refused(why) => self.refuse(sentence(&why)),
            Shown::Lost(why) => self.lose(sentence(&why), now),
        }
        self.is_new = true;
    }

    /// Returns which connection it is, and whether the program may have to be started.
    pub(super) fn begin(&mut self) -> (u64, bool) {
        self.number += 1;
        (self.is_connecting, self.replay) = (true, Replay::Expected);
        (self.number, self.phase == Phase::Starting)
    }

    pub(super) fn may_connect(&self) -> bool {
        self.is_here && self.visit.is_none() && self.room.is_some() && self.phase != Phase::Ended
    }

    /// `false` if nobody can type.
    pub(super) fn send_text(&mut self, text: &str) -> bool {
        if text.is_empty() || !self.can_type() {
            return false;
        }
        let bytes = self.terminal.paste(text);
        // Before it is on its way, because the system can end the app at any time.
        self.texts.sent(text);
        let typed = Typed::Text(text.to_owned());
        self.put(typed, |session| session.submit(&bytes))
    }

    /// `false` if nobody can type, or if no such key is known.
    pub(super) fn send_key(&mut self, name: &str, modifiers: Modifiers) -> bool {
        let is_letter = name.len() == 1 && name.as_bytes()[0].is_ascii_alphabetic();
        let bytes = match self.terminal.key(name, modifiers) {
            _ if modifiers.control && !is_letter => return false,
            Some(bytes) => bytes,
            None => name.as_bytes().to_vec(),
        };
        let typed = match modifiers {
            Modifiers { control: true, .. } => format!("ctrl+{name}"),
            Modifiers { shift: true, .. } => format!("shift+{name}"),
            _ => name.to_owned(),
        };
        self.put(Typed::Key(typed), |session| session.type_in(&bytes))
    }

    pub(super) fn type_in(&mut self, typed: Direct<'_>, times: usize) -> Option<bool> {
        let bytes = typed.bytes(&self.terminal)?;
        let visit = self.visit.as_ref().filter(|_| self.can_type());
        if let Some(visit) = visit {
            visit.session.type_in(&bytes.repeat(times));
        }
        Some(visit.is_some())
    }

    fn put(&mut self, typed: Typed, send: impl FnOnce(&Session)) -> bool {
        let can_type = self.can_type();
        if let Some(visit) = self.visit.as_ref().filter(|_| can_type) {
            send(&visit.session);
            self.on_its_way.push((typed, visit.session.on_its_way()));
        }
        can_type
    }

    /// The person knows of it now.
    pub(super) fn forget_unsure(&mut self) {
        for typed in self.unsure.drain(..) {
            if let Typed::Text(text) = typed {
                self.texts.arrived(&text);
            }
        }
        self.is_new = true;
    }
}
