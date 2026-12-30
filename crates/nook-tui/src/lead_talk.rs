//! The conversation with the lead of a project or a group: its screen, and who the keys are for.
//!
//! The daemon has the program and the conversation. This UI asks it to start the program when the
//! person opens the conversation, follows its terminal, and asks from time to time what there is to
//! know about it, because the program draws over everything that is written into its terminal.

use std::time::{Duration, SystemTime};

use nook_client::text::one_line;
use nook_core::protocol::{
    ClearedLead, Lead, LeadKey, LeadMark, LeadState, LeadStatus, LeadTask, Request, Response,
    SessionOutput,
};
use nook_core::terminal::TerminalSize;
use nook_core::ui_settings::{KeyAction, Window};
use ratatui::crossterm::event::{
    Event, KeyCode, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use ratatui::layout::Rect;
use vt100::{MouseProtocolMode, Parser};

use crate::app::{App, Bottom, Link};
use crate::asker::{Ask, Got, Then};
use crate::clipboard::FromAgent;
use crate::doc::{Doc, LineKind, Pager};
use crate::encode;
use crate::keys::{in_the_list, label as key_of};
use crate::parts::control;
use crate::select::Place;
use crate::session::{Command, Update, What};
use crate::talk::{
    AGAIN_AFTER, COPIES_WITHIN, Typed, empty_terminal, is_within, moused, scroll_back, size_of,
    typed,
};
use crate::talk_to::entry_of;

/// Who types makes no longer pause than this, so what comes after it is meant for the UI.
const TYPES_ON: Duration = Duration::from_secs(1);

/// Why the lead cannot be talked to now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Over {
    /// It did not start, and why.
    Refused(String),
    /// Its program has ended. The conversation is still there, as far as this UI knows.
    Ended,
    /// The conversation is over too, for example because somebody cleared it. Another one can have
    /// begun.
    Replaced,
    /// The user cleared it here.
    Cleared(Box<ClearedLead>),
}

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
    Over(Over),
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
    /// It broke, although the program can still run.
    Lost,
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
    pub(crate) of: LeadKey,
    /// What a person reads for the project or the group.
    pub(crate) label: String,
    pub(crate) phase: Phase,
    way: Way,
    pub(crate) parser: Parser<FromAgent>,
    /// The size that the terminal was given last.
    size: Option<TerminalSize>,
    released_at: Option<SystemTime>,
    /// What the daemon said about it last.
    pub(crate) lead: Option<Lead>,
    /// Everything that a person has to know of this conversation, since it was opened here. The
    /// daemon forgets some of it once somebody is attached, so nothing is taken out again. What can be
    /// settled meanwhile, such as a plan, stays in `lead`, which each answer replaces.
    pub(crate) said: Vec<String>,
    /// Why the daemon could not say how it stands, the last time that it was asked.
    pub(crate) problem: Option<String>,
    /// Whether the daemon was asked for that and has not answered.
    is_asking: bool,
    /// When the daemon said that last, or was asked for it.
    pub(crate) asked_at: Option<SystemTime>,
    /// Whether the daemon was asked to clear it and has not answered.
    pub(crate) is_clearing: bool,
    /// Why the daemon did not say that it is cleared, the last time that it was asked.
    pub(crate) not_cleared: Option<String>,
    /// Whether what there is to know is shown in place of the terminal.
    pub(crate) shows_notes: bool,
    pub(crate) notes: Pager,
    /// What [`notes`](Self::notes) has.
    written: Vec<(LineKind, String)>,
}

#[cfg(test)]
impl Clone for LeadTalk {
    fn clone(&self) -> Self {
        Self {
            of: self.of.clone(),
            label: self.label.clone(),
            phase: self.phase.clone(),
            parser: crate::fixtures::copy_of(&self.parser),
            lead: self.lead.clone(),
            said: self.said.clone(),
            problem: self.problem.clone(),
            not_cleared: self.not_cleared.clone(),
            notes: self.notes.clone(),
            written: self.written.clone(),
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
    /// What a person reads for the project or the group, also once the conversation is not open.
    pub(crate) label: String,
    pub(crate) what: Asked,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Asked {
    /// To start the program, if it does not run.
    Start,
    /// How it stands.
    Show,
    /// To clear the conversation.
    Clear,
    /// How all leads stand, which also has the numbers of the earlier conversations.
    List,
    /// Which tasks it has made in the conversation that is over.
    Tasks,
}

impl LeadTalk {
    fn new(of: LeadKey, label: String) -> Self {
        Self {
            number: 0,
            of,
            label,
            phase: Phase::Starting,
            way: Way::Opening(Try::First),
            parser: empty_terminal(),
            size: None,
            released_at: None,
            lead: None,
            said: Vec::new(),
            problem: None,
            is_asking: false,
            asked_at: None,
            is_clearing: false,
            not_cleared: None,
            shows_notes: false,
            notes: Pager::new(Doc::written(&[]), false),
            written: Vec::new(),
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

    /// Whether there is a conversation that can have changed since the daemon was asked.
    fn can_change(&self) -> bool {
        match self.phase {
            Phase::Attaching | Phase::Typing | Phase::Beside | Phase::Over(Over::Ended) => true,
            // One that could not go on is still there, and so are the plans in it.
            Phase::Over(Over::Refused(_)) => self.lead.is_some(),
            Phase::Starting | Phase::Over(Over::Replaced | Over::Cleared(_)) => false,
        }
    }

    /// Whether the keys of the UI have one that clears it. A lead that is refused can perhaps start
    /// without its conversation.
    pub(crate) fn can_be_cleared(&self) -> bool {
        let is_there = matches!(
            self.phase,
            Phase::Beside | Phase::Over(Over::Ended | Over::Refused(_))
        );
        is_there && !self.is_clearing
    }

    /// Takes in what the daemon says about the conversation. It says some things only once. What was new
    /// when the user came stays so until they come again, although the daemon counts it as seen now.
    fn take(&mut self, mut lead: Lead) {
        let new = self.lead.iter().flat_map(|it| &it.did);
        let new: Vec<_> = new.filter(|it| it.is_new).collect();
        for did in &mut lead.did {
            did.is_new |= new
                .iter()
                .any(|it| (it.at, &it.text) == (did.at, &did.text));
        }
        let known = self.lead.as_ref().map(|it| it.conversation);
        if known != Some(lead.conversation) {
            self.said.clear();
        }
        for said in &lead.said {
            if !self.said.contains(said) {
                self.said.push(said.clone());
            }
        }
        self.problem = None;
        self.lead = Some(lead);
    }

    fn end(&mut self, why: Over) {
        // Only the end of a program leaves something on its screen that is worth seeing.
        self.shows_notes |= why != Over::Ended;
        self.notes.go_to_start();
        (self.phase, self.way) = (Phase::Over(why), Way::Opening(Try::First));
    }

    /// Whether the user has to know that there is no way to its terminal now.
    pub(crate) fn is_lost(&self) -> bool {
        matches!(
            self.way,
            Way::Lost | Way::ToOpen(Try::Again) | Way::Opening(Try::Again)
        )
    }

    /// Whether the user waits for it, and types to it as soon as it is there.
    pub(crate) fn is_starting(&self) -> bool {
        matches!(self.phase, Phase::Starting | Phase::Attaching) && !self.is_lost()
    }

    /// Whether no terminal is there that would say that the conversation is over.
    fn is_adrift(&self) -> bool {
        self.way == Way::Lost || self.phase == Phase::Over(Over::Ended)
    }

    /// Takes in how the lead stands now.
    fn shown(&mut self, now: Lead) {
        let known = self.lead.as_ref().map(|it| it.conversation);
        if known != Some(now.conversation) {
            return self.end(Over::Replaced);
        }
        let runs = now.is_running;
        self.take(now);
        if runs && self.phase == Phase::Over(Over::Ended) {
            // Somebody has started it again elsewhere.
            (self.phase, self.way) = (Phase::Beside, Way::ToOpen(Try::Again));
            return;
        }
        match self.way {
            Way::Lost if runs => self.way = Way::ToOpen(Try::Again),
            Way::Lost => self.end(Over::Ended),
            // The terminal itself says when it ends.
            Way::ToOpen(_) | Way::Opening(_) | Way::Open => {}
        }
    }

    /// Whether the daemon lists this conversation among the earlier ones in `leads`.
    fn is_over_in(&self, leads: &[LeadStatus]) -> bool {
        let known = self.lead.as_ref().map(|it| it.conversation);
        let mut of_this = leads.iter().filter(|status| status.of == self.of);
        of_this.any(|status| known.is_some_and(|known| status.cleared.contains(&known)))
    }

    /// Takes in the `tasks` that the lead has made until the conversation was over.
    fn take_tasks(&mut self, tasks: Vec<LeadTask>, unread: &[String]) {
        if let Some(lead) = &mut self.lead {
            lead.tasks = tasks;
        }
        let unread = unread.iter().map(|why| one_line(why));
        self.said.extend(
            unread
                .map(|why| format!("Nook cannot say now which tasks the lead has made for {why}")),
        );
    }

    /// Takes in that the daemon cannot say how it stands.
    fn not_shown(&mut self, why: String) {
        // While the program runs or can still run, its terminal is what matters.
        self.shows_notes |= self.phase == Phase::Over(Over::Ended) && self.problem.is_none();
        self.problem = Some(why);
    }

    /// Makes [`notes`](Self::notes) say `lines`.
    pub(crate) fn write(&mut self, lines: Vec<(LineKind, String)>) {
        if lines != self.written {
            self.notes.replace(Doc::written(&lines));
            self.written = lines;
        }
    }

    /// Moves what is shown by `rows` down, or up.
    fn scroll(&mut self, rows: isize) {
        if self.shows_notes {
            self.notes.scroll(rows);
        } else {
            scroll_back(self.parser.screen_mut(), -rows);
        }
    }

    fn go_to_end(&mut self, last: bool) {
        match (self.shows_notes, last) {
            (true, true) => self.notes.go_to_end(),
            (true, false) => self.notes.go_to_start(),
            (false, true) => self.parser.screen_mut().set_scrollback(0),
            (false, false) => self.parser.screen_mut().set_scrollback(usize::MAX),
        }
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

    /// What `of` does now, if the daemon knows it and this UI hears from the daemon.
    pub(crate) fn state_of_lead(&self, of: &LeadKey) -> Option<LeadState> {
        let spaces = self.spaces.spaces_of(&entry_of(of));
        spaces.iter().find(|space| space.link == Link::Live)?;
        let mark = self.leads.iter().find(|mark| mark.of == *of);
        mark.map(|&LeadMark { state, .. }| state)
    }

    /// Opens the conversation with the lead `of` a project or a group, and has the daemon start
    /// its program.
    pub(crate) fn open_lead(&mut self, of: LeadKey) {
        let Some(label) = self.name_of(&entry_of(&of)) else {
            self.bottom = Bottom::Wrong(format!("The {of} is not in nook anymore."));
            return;
        };
        if let Err(why) = self.ensure_same_version() {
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
        (lead.size, lead.is_asking) = (None, false);
        (lead.shows_notes, lead.problem, lead.not_cleared) = (false, None, None);
        let request = Request::StartLead {
            lead: lead.of.clone(),
        };
        let then = lead.about(Asked::Start);
        self.asks.push(Ask::daemon(request, then));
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
            (Asked::Start, Ok(Response::Lead(now))) => {
                lead.take(now);
                lead.asked_at = Some(self.clock);
                (lead.phase, lead.way) = (Phase::Attaching, Way::ToOpen(Try::First));
            }
            (Asked::Start, got) => lead.end(Over::Refused(why_not(got))),
            (Asked::Show, got) => {
                lead.is_asking = false;
                match got {
                    // The answer to that says more.
                    _ if !lead.can_change() || lead.is_clearing => {}
                    Ok(Response::Lead(now)) => {
                        lead.shown(now);
                        if lead.phase == Phase::Over(Over::Replaced) {
                            self.look_back();
                        }
                    }
                    got => {
                        lead.not_shown(why_not(got));
                        if lead.is_adrift() {
                            // Perhaps it is over, which only the list of the leads tells.
                            lead.is_asking = true;
                            let then = lead.about(Asked::List);
                            self.asks.push(Ask::daemon(Request::ListLeads, then));
                        }
                    }
                }
            }
            (Asked::List, got) => {
                lead.is_asking = false;
                // Without an answer, it is asked again how the lead stands, and then this.
                let is_over =
                    matches!(&got, Ok(Response::Leads { leads }) if lead.is_over_in(leads));
                if is_over && lead.is_adrift() && !lead.is_clearing {
                    lead.problem = None;
                    lead.end(Over::Replaced);
                    self.look_back();
                }
            }
            (Asked::Tasks, Ok(Response::LeadTasks { tasks, unread })) => {
                lead.take_tasks(tasks, &unread);
            }
            (Asked::Tasks, got) => {
                let why = why_not(got);
                lead.said.push(format!(
                    "Nook cannot say now which tasks the lead has made since: {why}"
                ));
            }
            (Asked::Clear, Ok(Response::LeadCleared(cleared))) => {
                (lead.is_clearing, lead.problem) = (false, None);
                lead.end(Over::Cleared(Box::new(cleared)));
                self.to_session.push(Command::Close);
            }
            (Asked::Clear, got) => {
                lead.is_clearing = false;
                // It can be long, and says what helps.
                (lead.not_cleared, lead.shows_notes) = (Some(why_not(got)), true);
                lead.notes.go_to_start();
                // Its project or its group can be gone since.
                self.fit_lead();
            }
        }
    }

    /// Asks which tasks the lead has made until its conversation was over, and gives its terminal up.
    fn look_back(&mut self) {
        self.to_session.push(Command::Close);
        let Some(lead) = &self.lead else {
            return;
        };
        if let Some(Lead { conversation, .. }) = lead.lead {
            let request = Request::ListLeadTasks {
                lead: lead.of.clone(),
                conversation,
            };
            let then = lead.about(Asked::Tasks);
            self.asks.push(Ask::daemon(request, then));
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
        if lead.number != update.number || matches!(lead.phase, Phase::Over(_)) {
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
                    // Whoever reads the notes meanwhile would type to what they do not see.
                    let reads = lead.shows_notes;
                    lead.phase = if reads { Phase::Beside } else { Phase::Typing };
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
            What::Message(_) => {
                lead.end(Over::Ended);
                // Why it ended is asked at once.
                lead.asked_at = None;
            }
            What::Lost(why) => {
                // It is asked a while later, so that a terminal that nobody gets is not asked for
                // without an end.
                lead.asked_at = Some(now);
                let is_news = !lead.is_lost();
                lead.way = Way::Lost;
                if is_news {
                    let why = one_line(&why);
                    self.tell(Bottom::Wrong(format!("No way to the lead: {why}")));
                }
            }
        }
    }

    /// Attaches to the terminal of the lead and gives it the size of the area where it is drawn.
    /// Asks from time to time how the lead stands.
    pub(crate) fn settle_lead(&mut self) {
        let now = self.clock;
        let area = self.hits.text(Place::Agent);
        let Some(lead) = &mut self.lead else {
            return;
        };
        let size = area.and_then(size_of).or(lead.size);
        if let Some(size) = size {
            if let Way::ToOpen(which) = lead.way {
                lead.way = Way::Opening(which);
                lead.size = Some(size);
                self.to_session.push(Command::OpenLead {
                    number: lead.number,
                    lead: lead.of.clone(),
                    size,
                });
            } else if lead.way == Way::Open && lead.size != Some(size) {
                lead.size = Some(size);
                self.to_session.push(Command::Resize(size));
            }
        }
        // Without a daemon, nothing can be asked. The board says once it is back.
        let spaces = self.spaces.spaces_of(&entry_of(&lead.of));
        let has_daemon = spaces.iter().any(|space| space.link == Link::Live);
        let may_ask = has_daemon && lead.can_change() && !lead.is_asking && !lead.is_clearing;
        if may_ask && !is_within(lead.asked_at, AGAIN_AFTER, now) {
            (lead.is_asking, lead.asked_at) = (true, Some(now));
            let request = Request::ShowLead {
                lead: lead.of.clone(),
            };
            let then = lead.about(Asked::Show);
            self.asks.push(Ask::daemon(request, then));
        }
    }

    /// Closes the conversation of a project or a group that is gone, and says so. What it is
    /// called can have changed too.
    pub(crate) fn fit_lead(&mut self) {
        let Some(of) = self.lead.as_ref().map(|lead| lead.of.clone()) else {
            return;
        };
        let label = self.name_of(&entry_of(&of));
        let Some(lead) = &mut self.lead else {
            return;
        };
        if let Some(label) = label {
            lead.label = label;
            return;
        }
        let is_to_read = matches!(lead.phase, Phase::Over(Over::Cleared(_) | Over::Replaced));
        if lead.is_clearing || is_to_read {
            // What is said about its end is said only once.
            return;
        }
        let label = one_line(&lead.label);
        self.with_the_keys_kept(Self::close_lead);
        let kind = of.kind();
        self.tell(Bottom::Message(format!(
            "The {kind} {label} is gone, and so the conversation with its lead is closed."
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
        if !matches!(lead.phase, Phase::Over(_)) {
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
            Phase::Beside => (lead.phase, lead.shows_notes) = (Phase::Typing, false),
            Phase::Over(_) => self.start_lead(),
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
            KeyAction::Up => lead.scroll(-1),
            KeyAction::Down => lead.scroll(1),
            KeyAction::HalfUp => lead.scroll(-half),
            KeyAction::HalfDown => lead.scroll(half),
            // The second `g` of `g g` changes nothing.
            KeyAction::First => lead.go_to_end(false),
            KeyAction::Last => lead.go_to_end(true),
            KeyAction::OtherPart => {
                lead.shows_notes = !lead.shows_notes;
                if lead.phase == Phase::Typing {
                    lead.phase = Phase::Beside;
                }
            }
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
        let why_not = match lead.phase {
            _ if lead.is_clearing => return,
            // Without the conversation, one that is refused can perhaps start.
            Phase::Typing | Phase::Beside | Phase::Over(Over::Ended | Over::Refused(_)) => None,
            Phase::Starting | Phase::Attaching => Some("The lead has not started yet."),
            Phase::Over(_) => Some("There is nothing to clear."),
        };
        if let Some(why_not) = why_not {
            self.bottom = Bottom::Message(why_not.to_owned());
            return;
        }
        (lead.is_clearing, lead.not_cleared) = (true, None);
        let request = Request::ClearLead {
            lead: lead.of.clone(),
        };
        let then = lead.about(Asked::Clear);
        self.asks.push(Ask::daemon(request, then));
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
