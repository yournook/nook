//! The conversation with the lead of a project: its screen, and who the keys are for.
//!
//! The daemon has the program and the conversation. This UI asks it to start the program when the
//! person opens the conversation, and follows its terminal.

use std::time::{Duration, SystemTime};

use nook_client::text::one_line;
use nook_protocol::protocol::{Request, Response, SessionOutput};
use nook_protocol::terminal::TerminalSize;

use crate::app::{App, Bottom, Link};
use crate::asker::{Ask, Got, Then};
use crate::clipboard::FromAgent;
use crate::encode;
use crate::keys::{in_the_list, label as key_of};
use crate::machine::ProjectKey;
use crate::parts::control;
use crate::project_group::Entry;
use crate::select::Place;
use crate::session::{Command, Update, What};
use crate::talk::{
    AGAIN_AFTER, COPIES_WITHIN, Typed, empty_terminal, is_within, moused, scroll_back, size_of,
    typed,
};
use crate::ui_settings::{KeyAction, Window};

use ratatui::crossterm::event::{
    Event, KeyCode, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use ratatui::layout::Rect;
use vt100::{MouseProtocolMode, Parser};

/// Who types makes no longer pause than this, so what comes after it is meant for the UI.
const TYPES_ON: Duration = Duration::from_secs(1);

/// How far the conversation is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Phase {
    /// The daemon was asked to start the program.
    Starting,
    /// The program runs, and there is no way to its terminal yet.
    Attaching,
    /// The keys go to the lead.
    Typing,
    /// The program runs, and the keys are those of the UI.
    Beside,
    /// The program has ended. The next one goes on in the conversation if it can.
    Ended,
}

/// How the way to the terminal of the lead stands. The phase stays while it is lost, so that what
/// the user types is not taken for keys of the UI.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Way {
    /// It is opened once it is known how much room the terminal has.
    ToOpen(Try),
    /// It is being opened, or nothing asked for it yet.
    Opening(Try),
    Open,
    /// It broke then, although the program can still run. It is tried again a while later.
    Lost(SystemTime),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Try {
    First,
    /// It broke before, and the user knows.
    Again,
}

/// An open conversation with a lead.
pub(crate) struct LeadTalk {
    /// What tells its messages and answers from those of an earlier one. Each start has its own.
    pub(crate) number: u64,
    pub(crate) of: ProjectKey,
    /// What a person reads for the project.
    pub(crate) label: String,
    pub(crate) phase: Phase,
    way: Way,
    pub(crate) parser: Parser<FromAgent>,
    /// The size that the terminal was given last.
    size: Option<TerminalSize>,
    released_at: Option<SystemTime>,
    /// Whether the daemon was asked to clear it and has not answered.
    pub(crate) is_clearing: bool,
}

#[cfg(test)]
impl Clone for LeadTalk {
    fn clone(&self) -> Self {
        Self {
            of: self.of.clone(),
            label: self.label.clone(),
            phase: self.phase.clone(),
            parser: crate::fixtures::copy_of(&self.parser),
            ..*self
        }
    }
}

#[cfg(test)]
impl std::fmt::Debug for LeadTalk {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LeadTalk")
            .field("number", &self.number)
            .field("of", &self.of)
            .field("phase", &self.phase)
            .finish_non_exhaustive()
    }
}

/// What the daemon was asked about a lead, and in which conversation.
#[derive(Debug)]
#[cfg_attr(test, derive(Clone))]
pub(crate) struct AboutLead {
    pub(crate) number: u64,
    /// What a person reads for the project, also once the conversation is not open.
    pub(crate) label: String,
    pub(crate) what: Asked,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Asked {
    /// To start the program, if it does not run.
    Start,
    /// To clear the conversation.
    Clear,
}

impl LeadTalk {
    fn new(of: ProjectKey, label: String) -> Self {
        Self {
            number: 0,
            of,
            label,
            phase: Phase::Starting,
            way: Way::Opening(Try::First),
            parser: empty_terminal(),
            size: None,
            released_at: None,
            is_clearing: false,
        }
    }

    /// Whether the user can talk with it.
    pub(crate) fn is_open(&self) -> bool {
        matches!(self.phase, Phase::Typing | Phase::Beside)
    }

    /// Whether the lead gets what the mouse does in its screen.
    pub(crate) fn has_the_mouse(&self) -> bool {
        let mode = self.parser.screen().mouse_protocol_mode();
        self.is_open() && mode != MouseProtocolMode::None
    }

    /// Whether the keys of the UI have one that clears it.
    pub(crate) fn can_be_cleared(&self) -> bool {
        matches!(self.phase, Phase::Beside | Phase::Ended) && !self.is_clearing
    }

    fn end(&mut self) {
        (self.phase, self.way) = (Phase::Ended, Way::Opening(Try::First));
    }

    /// Whether the user has to know that there is no way to its terminal now.
    pub(crate) fn is_lost(&self) -> bool {
        matches!(
            self.way,
            Way::Lost(_) | Way::ToOpen(Try::Again) | Way::Opening(Try::Again)
        )
    }

    /// Whether the user waits for it, and types to it as soon as it is there.
    pub(crate) fn is_starting(&self) -> bool {
        matches!(self.phase, Phase::Starting | Phase::Attaching) && !self.is_lost()
    }

    fn go_to_end(&mut self, last: bool) {
        let rows = if last { 0 } else { usize::MAX };
        self.parser.screen_mut().set_scrollback(rows);
    }

    fn about(&self, what: Asked) -> Then {
        Then::Lead(AboutLead {
            number: self.number,
            label: self.label.clone(),
            what,
        })
    }
}

impl App {
    /// Whether the keys go to a lead now.
    pub(crate) fn types_to_the_lead(&self) -> bool {
        let types = self.lead.as_ref().map(|lead| &lead.phase) == Some(&Phase::Typing);
        types && !self.is_covered() && !self.bottom.asks()
    }

    /// Opens the conversation with the lead `of` a project, and has the daemon start its program.
    pub(crate) fn open_lead(&mut self, of: ProjectKey) {
        let Some(label) = self.name_of(&Entry::Project(of.clone())) else {
            self.bottom = Bottom::Wrong(format!("The project {} is not in nook anymore.", of.name));
            return;
        };
        if let Err(why) = self.ensure_same_version(&of) {
            self.bottom = Bottom::Wrong(why);
            return;
        }
        self.lead = Some(Box::new(LeadTalk::new(of, label)));
        self.start_lead();
    }

    /// Asks the daemon to start the program of the open lead, or to say that it runs.
    fn start_lead(&mut self) {
        let number = self.next_number();
        let Some(lead) = &mut self.lead else {
            return;
        };
        lead.number = number;
        lead.phase = Phase::Starting;
        lead.parser = empty_terminal();
        lead.size = None;
        let request = Request::StartLead {
            project: lead.of.name.clone(),
        };
        let then = lead.about(Asked::Start);
        self.asks.push(Ask::daemon(lead.of.machine, request, then));
    }

    /// Takes in what the daemon answered about a lead.
    pub(crate) fn lead_answered(&mut self, about: AboutLead, got: Result<Got, String>) {
        self.with_the_keys_kept(|this| this.take_answer(about, got));
    }

    fn take_answer(&mut self, about: AboutLead, got: Result<Got, String>) {
        let got = match got {
            Ok(Got::Response(response)) => Ok(response),
            Ok(other) => Err(other.unexpected()),
            Err(why) => Err(why),
        };
        let AboutLead {
            number,
            label,
            what,
        } = about;
        let label = one_line(&label);
        let Some(lead) = self.lead.as_mut().filter(|lead| lead.number == number) else {
            // The user left, and has to know what became of what they asked for.
            if let (Asked::Start, Err(why)) = (what, got) {
                let why = one_line(&why);
                self.tell(Bottom::Wrong(format!(
                    "The lead of {label} did not start: {why}"
                )));
            }
            return;
        };
        match (what, got) {
            (Asked::Start, Ok(Response::LeadStarted)) => {
                (lead.phase, lead.way) = (Phase::Attaching, Way::ToOpen(Try::First));
            }
            (Asked::Start, got) => {
                let why = why_not(got);
                self.close_lead();
                let says = format!("The lead of {label} did not start: {why}");
                self.tell(Bottom::Wrong(says));
            }
            (Asked::Clear, Ok(Response::LeadCleared { .. })) => {
                self.close_lead();
                let says = format!("The conversation with the lead of {label} is cleared.");
                self.tell(Bottom::done(says));
            }
            (Asked::Clear, got) => {
                lead.is_clearing = false;
                let why = why_not(got);
                self.tell(Bottom::Wrong(format!("It is not cleared: {why}")));
                // Its project can be gone since.
                self.fit_lead();
            }
        }
    }

    /// Takes in what comes from the terminal of the lead.
    pub(crate) fn lead_session(&mut self, update: Update) {
        self.with_the_keys_kept(|this| this.hear_lead(update));
    }

    fn hear_lead(&mut self, update: Update) {
        let now = self.clock;
        let Some(lead) = &mut self.lead else {
            return;
        };
        if lead.number != update.number || lead.phase == Phase::Ended {
            return;
        }
        match update.what {
            What::Message(Response::SessionResized(size)) => {
                let is_back = lead.is_lost();
                lead.way = Way::Open;
                if is_back {
                    // All that the program printed comes again.
                    lead.parser = empty_terminal();
                }
                if lead.phase == Phase::Attaching {
                    lead.phase = Phase::Typing;
                }
                lead.parser.screen_mut().set_size(size.rows, size.cols);
                if is_back {
                    self.tell(Bottom::Message("The lead is back.".to_owned()));
                }
            }
            What::Message(Response::SessionOutput(SessionOutput { bytes })) => {
                lead.parser.process(&bytes);
                let copied = lead.parser.callbacks_mut().take();
                let may_copy = is_within(lead.released_at, COPIES_WITHIN, now);
                if let Some(text) = copied.filter(|_| may_copy)
                    && self.copy(&text)
                    && let Some(lead) = &mut self.lead
                {
                    lead.released_at = None;
                }
            }
            What::Message(last) => {
                lead.end();
                if matches!(last, Response::Error { .. }) {
                    self.tell(Bottom::Wrong(why_not(Ok(last))));
                }
            }
            What::Lost(why) => {
                let is_news = !lead.is_lost();
                lead.way = Way::Lost(now);
                if is_news {
                    let why = one_line(&why);
                    self.tell(Bottom::Wrong(format!("No way to the lead: {why}")));
                }
            }
        }
    }

    /// Attaches to the terminal of the lead and gives it the size of the area where it is drawn.
    /// Tries a lost way again from time to time.
    pub(crate) fn settle_lead(&mut self) {
        let now = self.clock;
        let area = self.hits.text(Place::Agent);
        let Some(lead) = &mut self.lead else {
            return;
        };
        // Without a daemon, nothing can be asked. The board says once it is back.
        let space = self.spaces.by_project(&lead.of);
        let has_daemon = space.is_some_and(|space| space.link == Link::Live);
        if let Way::Lost(at) = lead.way
            && has_daemon
            && !is_within(Some(at), AGAIN_AFTER, now)
        {
            lead.way = Way::ToOpen(Try::Again);
        }
        let size = area.and_then(size_of).or(lead.size);
        if let Some(size) = size {
            if let Way::ToOpen(which) = lead.way {
                lead.way = Way::Opening(which);
                lead.size = Some(size);
                self.to_session.push(Command::OpenLead {
                    number: lead.number,
                    project: lead.of.clone(),
                    size,
                });
            } else if lead.way == Way::Open && lead.size != Some(size) {
                lead.size = Some(size);
                self.to_session.push(Command::Resize(size));
            }
        }
    }

    /// Closes the conversation of a project that is gone, and says so. What it is called can have
    /// changed too.
    pub(crate) fn fit_lead(&mut self) {
        let Some(of) = self.lead.as_ref().map(|lead| lead.of.clone()) else {
            return;
        };
        let label = self.name_of(&Entry::Project(of));
        let Some(lead) = &mut self.lead else {
            return;
        };
        if let Some(label) = label {
            lead.label = label;
            return;
        }
        if lead.is_clearing {
            // What is said about its end is said only once.
            return;
        }
        let label = one_line(&lead.label);
        self.with_the_keys_kept(Self::close_lead);
        self.tell(Bottom::Message(format!(
            "The project {label} is gone, and so the conversation with its lead is closed."
        )));
    }

    /// Closes the conversation. The program goes on.
    fn close_lead(&mut self) {
        self.lead = None;
        self.to_session.push(Command::Close);
    }

    /// Goes back to what was there before the conversation.
    pub(crate) fn leave_lead(&mut self) {
        let Some(lead) = &self.lead else {
            return;
        };
        if lead.is_clearing {
            // What the answer says is said only once.
            self.bottom = Bottom::Message("Wait until the conversation is cleared.".to_owned());
            return;
        }
        if lead.phase != Phase::Ended {
            let label = one_line(&lead.label);
            // The window behind it has the keys then.
            self.close_lead();
            let keys = self.keys();
            let goes_back = "goes back to it.";
            let goes_back = match key_of(&keys, KeyAction::Talk) {
                key if !key.is_empty() => format!(" {key} {goes_back}"),
                // `:talk` is about the agent of a task.
                _ if key_of(&keys.on(Window::Projects), KeyAction::Talk).is_empty() => {
                    String::new()
                }
                _ => format!(" {}", in_the_list(&keys, KeyAction::Talk, goes_back)),
            };
            let says = format!("The lead of {label} is still there.{goes_back}");
            self.bottom = Bottom::Message(says);
            return;
        }
        self.close_lead();
    }

    /// Passes `bytes` to the lead.
    fn type_to_lead(&mut self, bytes: Vec<u8>) {
        let Some(lead) = self.lead.as_mut().filter(|_| !bytes.is_empty()) else {
            return;
        };
        if lead.is_lost() {
            let why = "There is no way to the lead now, so it did not get this.";
            self.bottom = Bottom::Wrong(why.to_owned());
            return;
        }
        lead.parser.screen_mut().set_scrollback(0);
        self.to_session.push(Command::Type(bytes));
    }

    /// Lets `change` change how the conversation stands, which nobody asked for right now. The key that
    /// the user presses next must not mean something else because of that.
    fn with_the_keys_kept(&mut self, change: impl FnOnce(&mut Self)) {
        let phase = |app: &Self| app.lead.as_ref().map(|lead| lead.phase.clone());
        let (typed, before) = (self.types_to_the_lead(), phase(self));
        change(self);
        if phase(self) != before {
            // It has other entries now.
            self.menu = None;
        }
        if typed && !self.types_to_the_lead() {
            self.unheard = Some(self.clock);
        }
    }

    /// Whether `event` is typed to a lead that is not there yet, or not anymore. A letter of it would
    /// clear the conversation, or do something to a task on the board.
    pub(crate) fn is_typed_to_nobody(&mut self, event: &Event) -> bool {
        let is_text = match event {
            Event::Paste(_) => true,
            Event::Key(key) => {
                key.code != KeyCode::Esc
                    && (!key.modifiers.contains(KeyModifiers::CONTROL)
                        || self.action_of(*key).is_some()
                        || self.begins(*key, false).is_some())
            }
            _ => false,
        };
        if !is_text || self.types_to_the_lead() {
            return false;
        }
        let is_free = !self.is_covered() && !self.bottom.asks();
        let starts = is_free && self.lead.as_ref().is_some_and(|lead| lead.is_starting());
        if !starts && !is_within(self.unheard, TYPES_ON, self.clock) {
            return false;
        }
        self.unheard = Some(self.clock);
        let why = if starts {
            "The lead is not there yet, so it did not get this. esc goes back."
        } else {
            "The lead is gone, so it did not get this."
        };
        // Without a window, the last row says why there is none.
        if self.lead.is_some() {
            self.bottom = Bottom::Wrong(why.to_owned());
        }
        true
    }

    /// Passes `event` to the lead if the user types to it. Returns whether that was all.
    pub(crate) fn lead_event(&mut self, event: &Event) -> bool {
        if !self.types_to_the_lead() {
            return false;
        }
        let Some(lead) = &mut self.lead else {
            return false;
        };
        let typed = match typed(event, lead.parser.screen()) {
            Typed::Mouse => return false,
            Typed::Nothing => return true,
            typed => typed,
        };
        lead.released_at = None;
        self.bottom = typed.says("lead");
        match typed {
            Typed::Stop => lead.phase = Phase::Beside,
            Typed::Bytes { bytes, .. } => self.type_to_lead(bytes),
            Typed::OtherScript | Typed::Mouse | Typed::Nothing => {}
        }
        true
    }

    /// Gives the lead the keys and shows its terminal, or starts its program again.
    fn go_on_with_lead(&mut self) {
        let Some(lead) = self.lead.as_mut().filter(|lead| !lead.is_clearing) else {
            return;
        };
        match lead.phase {
            Phase::Beside => lead.phase = Phase::Typing,
            Phase::Ended => self.start_lead(),
            // It opens by itself.
            Phase::Starting | Phase::Attaching | Phase::Typing => {}
        }
    }

    /// Does what `ctrl` with `code` does in the conversation with a lead, if that cannot be changed.
    pub(crate) fn lead_control(&mut self, code: KeyCode) {
        let Some(lead) = &mut self.lead else {
            return;
        };
        match code {
            // The button for it was clicked.
            KeyCode::Char('g') if lead.phase == Phase::Typing => lead.phase = Phase::Beside,
            KeyCode::Char('g') if lead.phase == Phase::Beside => {
                let bytes = encode::key(control('g'), lead.parser.screen());
                self.go_on_with_lead();
                self.bottom = Bottom::done("ctrl+g went to the lead.");
                self.type_to_lead(bytes);
            }
            _ => {}
        }
    }

    /// Does what the key `code` does in the conversation with a lead, if that cannot be changed.
    pub(crate) fn lead_key(&mut self, code: KeyCode) {
        let Some(lead) = &self.lead else {
            return;
        };
        match code {
            // While the user types, only what was clicked comes here.
            KeyCode::Enter if lead.phase == Phase::Typing => {
                let bytes = encode::key(code.into(), lead.parser.screen());
                self.type_to_lead(bytes);
            }
            KeyCode::Esc => self.leave_lead(),
            code => self.other_key(code),
        }
    }

    /// Does `action` in the conversation with a lead. Returns whether it is one of its own.
    pub(crate) fn lead_does(&mut self, action: KeyAction) -> bool {
        let Some(lead) = &mut self.lead else {
            return false;
        };
        let half = lead.size.map_or(0, |size| size.rows.get() / 2);
        let half = isize::try_from(half).unwrap_or(1);
        match action {
            KeyAction::Back => self.leave_lead(),
            KeyAction::Up => scroll_back(lead.parser.screen_mut(), 1),
            KeyAction::Down => scroll_back(lead.parser.screen_mut(), -1),
            KeyAction::HalfUp => scroll_back(lead.parser.screen_mut(), half),
            KeyAction::HalfDown => scroll_back(lead.parser.screen_mut(), -half),
            // The second `g` of `g g` changes nothing.
            KeyAction::First => lead.go_to_end(false),
            KeyAction::Last => lead.go_to_end(true),
            KeyAction::Talk | KeyAction::Open => self.go_on_with_lead(),
            KeyAction::Clear => self.clear_lead(),
            _ => return false,
        }
        true
    }

    /// Asks the daemon to clear the conversation.
    fn clear_lead(&mut self) {
        let Some(lead) = &mut self.lead else {
            return;
        };
        if lead.is_clearing {
            return;
        }
        if matches!(lead.phase, Phase::Starting | Phase::Attaching) {
            self.bottom = Bottom::Message("The lead has not started yet.".to_owned());
            return;
        }
        lead.is_clearing = true;
        let request = Request::ClearLead {
            project: lead.of.name.clone(),
        };
        let then = lead.about(Asked::Clear);
        self.asks.push(Ask::daemon(lead.of.machine, request, then));
    }

    /// Does what `mouse` does over the terminal of the lead, which is drawn in `area`.
    pub(crate) fn lead_mouse(&mut self, mouse: MouseEvent, area: Rect) {
        let typing = self.types_to_the_lead();
        let Some(lead) = &mut self.lead else {
            return;
        };
        let is_click = mouse.kind == MouseEventKind::Down(MouseButton::Left);
        if is_click && lead.phase == Phase::Beside && !lead.is_clearing {
            lead.phase = Phase::Typing;
        }
        let is_release = mouse.kind == MouseEventKind::Up(MouseButton::Left);
        if is_release && typing && lead.has_the_mouse() {
            lead.released_at = Some(self.clock);
        }
        if let Some(bytes) = moused(lead.parser.screen_mut(), mouse, area, typing) {
            self.type_to_lead(bytes);
        }
    }
}

/// Why the daemon did not do what it was asked for.
fn why_not(got: Result<Response, String>) -> String {
    let why = got.map_or_else(|why| why, |other| Got::Response(other).unexpected());
    one_line(&why)
}

#[cfg(test)]
mod tests;
