//! What is known of a conversation at one moment, and what is next. It has no thread and no clock.

use std::time::Instant;

use nook_protocol::chat::TextOutcome;
use nook_protocol::project::ProjectName;
use nook_protocol::protocol::SessionPlace;
use nook_protocol::terminal::{TerminalSize, is_farewell};

use super::{
    AGAIN_AFTER, Direct, LAST_ENTRIES, LAST_MOMENT, LEAVES_AFTER, LONGEST_PAUSE, LOOK_AGAIN,
    PICTURE, Phase, STEADY_AFTER, Texts, Typed, View,
};
use crate::chat::{Chat, Press, Wish};
use crate::clean::sentence;
use crate::session::{OnItsWay, Session, Shown};
use crate::terminal::Terminal;
use crate::terminal::keys::Modifiers;

pub(super) struct Visit {
    pub(super) session: Session,
    /// What the daemon was told. `None` in a chat, which has no size.
    pub(super) size: Option<TerminalSize>,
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
    /// Up to where the terminal has the output.
    pub(super) place: SessionPlace,
    /// This agent can be shown as a chat.
    pub(super) has_chat: bool,
    pub(super) chat: Chat,
    /// How many entries of the chat to ask for.
    pub(super) last: usize,
    pub(super) view: View,
    /// What the person wants to see instead, and until when what they typed can still arrive.
    pub(super) switches: Option<(View, Instant)>,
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
    /// The program has read them, but an agent that ends may not have read them anymore.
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
            place: SessionPlace::default(),
            has_chat: false,
            chat: Chat::default(),
            last: LAST_ENTRIES,
            view: View::Terminal,
            switches: None,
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
        self.view == View::Terminal && self.is_open()
    }

    pub(super) fn can_chat(&self) -> bool {
        self.view == View::Chat && self.is_open()
    }

    fn is_open(&self) -> bool {
        self.visit.is_some()
            && self.switches.is_none()
            && self.is_here
            && self.phase == Phase::Open
            && self.replay == Replay::Over
    }

    /// Once what was typed has arrived.
    pub(super) fn show(&mut self, view: View, now: Instant) {
        let wanted = self.switches.map_or(self.view, |(view, _)| view);
        if view != wanted {
            self.switches = (view != self.view).then(|| (view, now + LEAVES_AFTER));
            self.is_new = true;
        }
    }

    /// The entries of the chat come again, and more of them.
    pub(super) fn show_earlier(&mut self, now: Instant) {
        if self.can_chat() {
            self.last = self.last.saturating_mul(5);
            self.hang_up();
            self.try_now(now);
        }
    }

    /// Does what it is time for, and returns when to look again.
    pub(super) fn go_on(&mut self, now: Instant) -> Option<Instant> {
        let mut next: Option<Instant> = None;
        let mut wake = |at: Instant| next = Some(next.map_or(at, |next| next.min(at)));
        if let Some(visit) = &mut self.visit {
            let is_other = |room: &TerminalSize| visit.size.is_some_and(|size| size != *room);
            if let Some(room) = self.room.filter(|room| is_other(room) && self.is_here) {
                let at = self.room_since + STEADY_AFTER;
                if at <= now {
                    visit.session.resize(room);
                    visit.size = Some(room);
                } else {
                    wake(at);
                }
            }
            let session = &visit.session;
            self.on_its_way
                .retain_mut(|(typed, sent)| !is_done(typed, sent, session));
            self.arrived.retain(|(_, at)| *at + LAST_MOMENT > now);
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
        if let Some((view, at)) = self.switches {
            if self.on_its_way.is_empty() || at <= now {
                self.hang_up();
                self.try_now(now);
                (self.view, self.switches) = (view, None);
            } else {
                wake(at);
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
                if !is_done(&typed, &mut sent, &visit.session) {
                    self.unsure.push(typed);
                }
            }
        }
        self.is_new = true;
    }

    pub(super) fn end(&mut self) {
        self.hang_up();
        (self.phase, self.lost) = (Phase::Ended, None);
    }

    /// Of the first text that is on its way.
    fn has_heard_of_text(&mut self, is_entered: bool, now: Instant) {
        let mut all = self.on_its_way.iter();
        let Some(at) = all.position(|(typed, _)| matches!(typed, Typed::Text(_))) else {
            return;
        };
        match self.on_its_way.remove(at).0 {
            Typed::Text(text) if is_entered => {
                self.texts.arrived(&text);
                self.arrived.push((text, now));
            }
            typed => self.unsure.push(typed),
        }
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

    /// The program is there.
    fn is_there(&mut self) {
        self.lost = None;
        if self.phase == Phase::Starting {
            self.phase = Phase::Open;
        }
    }

    /// `place` is where the terminal is after this.
    pub(super) fn hear(&mut self, shown: Shown, place: &SessionPlace, now: Instant) {
        if matches!(
            shown,
            Shown::Found { .. } | Shown::Output(_) | Shown::Resized(_)
        ) {
            self.place.clone_from(place);
        }
        match shown {
            Shown::Found { goes_on, has_chat } => {
                self.has_chat = has_chat;
                if goes_on {
                    self.replay = Replay::Runs;
                    self.is_there();
                }
            }
            Shown::Output(bytes) => {
                self.terminal.print(&bytes);
                if self.replay == Replay::Runs {
                    // Nobody sees it on the way.
                    return;
                }
                self.unseen += bytes.len();
            }
            Shown::Resized(size) => {
                self.is_there();
                if self.replay == Replay::Expected {
                    self.terminal = Terminal::default();
                    self.replay = Replay::Runs;
                }
                self.terminal.set_size(size);
            }
            Shown::CaughtUp => {
                (self.replay, self.tries) = (Replay::Over, 0);
                // That was long ago.
                let _ = self.terminal.take_copied();
            }
            Shown::Submitted(is_entered) => self.has_heard_of_text(is_entered, now),
            Shown::Entries {
                from,
                entries,
                has_earlier,
            } => {
                self.has_chat = true;
                self.is_there();
                self.chat.hear_entries(from, entries, has_earlier);
            }
            Shown::Now(chat_now) => {
                self.is_there();
                (self.replay, self.tries) = (Replay::Over, 0);
                self.chat.hear_now(chat_now);
            }
            Shown::NoChat => {
                self.hang_up();
                self.try_now(now);
                (self.has_chat, self.view, self.switches) = (false, View::Terminal, None);
            }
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
        self.chat.begin();
        (self.number, self.phase == Phase::Starting)
    }

    pub(super) fn may_connect(&self) -> bool {
        let has_room = self.view == View::Chat || self.room.is_some();
        self.is_here
            && self.visit.is_none()
            && self.switches.is_none()
            && has_room
            && self.phase != Phase::Ended
    }

    /// `answers` is the question that the person saw at the field.
    pub(super) fn say(&mut self, text: &str, answers: Option<&str>, erase: bool) -> Option<Wish> {
        if !self.can_chat() {
            return None;
        }
        self.is_new = true;
        let wish = self.chat.send(text, answers, erase);
        if let Some(Wish::Say { text, .. }) = &wish {
            self.texts.sent(text);
        }
        wish
    }

    pub(super) fn press(&mut self, question: &str, press: Press, written: &str) -> Option<Wish> {
        if !self.can_chat() {
            return None;
        }
        self.is_new = true;
        self.chat.press(question, press, written)
    }

    /// Of a text from the chat.
    pub(super) fn hear_of_text(&mut self, text: &str, outcome: Result<TextOutcome, String>) {
        // Without the page, nobody has it anymore but the device.
        if !self.closes || outcome == Ok(TextOutcome::Taken) {
            self.texts.arrived(text);
        }
        self.chat.hear_of_text(outcome);
        self.is_new = true;
    }

    /// A program that was started anew has nothing of the one before.
    pub(super) fn start_again(&mut self, now: Instant) {
        if self.phase == Phase::Ended {
            (self.phase, self.failure) = (Phase::Starting, None);
            self.try_now(now);
            (self.terminal, self.place) = (Terminal::default(), SessionPlace::default());
            self.is_new = true;
        }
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

/// A key needs the daemon only. Of a text, the daemon tells when its enter was typed.
fn is_done(typed: &Typed, sent: &mut OnItsWay, session: &Session) -> bool {
    matches!(typed, Typed::Key(_)) && session.has_arrived(sent)
}
