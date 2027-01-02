//! A window with the terminal of a program that belongs to no run: a lead, or the shell of the person.

mod whom;

use std::time::SystemTime;

use nook_client::text::one_line;
use nook_protocol::open_terminal::{agent_works, agent_works_too};
use nook_protocol::project::ProjectName;
use nook_protocol::protocol::{Response, SessionOutput};
use nook_protocol::terminal::TerminalSize;
use nook_words::{list, say};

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
use nook_client::ui_settings::{KeyAction, Screen, Window};

pub(crate) use whom::{ShellOf, Whom};

use ratatui::crossterm::event::{Event, KeyCode, MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::Rect;
use vt100::{MouseProtocolMode, Parser};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Phase {
    Starting,
    Attaching,
    Typing,
    Beside,
    /// The next program goes on in the conversation if it can.
    Ended,
}

/// The phase stays while the way to the terminal is lost, so that what the user types is not taken
/// for keys of the UI.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Way {
    ToOpen(Try),
    /// Also if nothing asked for it yet.
    Opening(Try),
    Open,
    /// The program can still run. It is tried again a while later.
    Lost(SystemTime),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Try {
    First,
    /// It broke before, and the user knows.
    Again,
}

pub(crate) struct Console {
    pub(crate) number: u64,
    pub(crate) whom: Whom,
    pub(crate) label: String,
    /// Those of the group of a lead when the program started.
    projects: Vec<ProjectName>,
    pub(crate) phase: Phase,
    way: Way,
    pub(crate) parser: Parser<FromAgent>,
    /// The size that the terminal was given last.
    size: Option<TerminalSize>,
    released_at: Option<SystemTime>,
    pub(crate) is_ending: bool,
}

#[cfg(test)]
impl Clone for Console {
    fn clone(&self) -> Self {
        Self {
            whom: self.whom.clone(),
            label: self.label.clone(),
            projects: self.projects.clone(),
            phase: self.phase.clone(),
            parser: crate::fixtures::copy_of(&self.parser),
            ..*self
        }
    }
}

#[cfg(test)]
impl std::fmt::Debug for Console {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Console")
            .field("number", &self.number)
            .field("whom", &self.whom)
            .field("phase", &self.phase)
            .finish_non_exhaustive()
    }
}

/// Also in which window.
#[derive(Debug)]
#[cfg_attr(test, derive(Clone))]
pub(crate) struct AboutConsole {
    pub(crate) number: u64,
    pub(crate) whom: Whom,
    pub(crate) label: String,
    pub(crate) what: Asked,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Asked {
    Start,
    /// Clears the conversation with a lead, or closes a terminal.
    End,
}

impl Console {
    fn new(whom: Whom, label: String) -> Self {
        Self {
            number: 0,
            whom,
            label,
            projects: Vec::new(),
            phase: Phase::Starting,
            way: Way::Opening(Try::First),
            parser: empty_terminal(),
            size: None,
            released_at: None,
            is_ending: false,
        }
    }

    pub(crate) fn is_open(&self) -> bool {
        matches!(self.phase, Phase::Typing | Phase::Beside)
    }

    pub(crate) fn has_the_mouse(&self) -> bool {
        let mode = self.parser.screen().mouse_protocol_mode();
        self.is_open() && mode != MouseProtocolMode::None
    }

    pub(crate) fn can_be_ended(&self) -> bool {
        matches!(self.phase, Phase::Beside | Phase::Ended) && !self.is_ending
    }

    fn end(&mut self) {
        (self.phase, self.way) = (Phase::Ended, Way::Opening(Try::First));
    }

    /// The user has to know it.
    pub(crate) fn is_lost(&self) -> bool {
        matches!(
            self.way,
            Way::Lost(_) | Way::ToOpen(Try::Again) | Way::Opening(Try::Again)
        )
    }

    /// What the user types goes to it as soon as it is there.
    pub(crate) fn is_starting(&self) -> bool {
        matches!(self.phase, Phase::Starting | Phase::Attaching) && !self.is_lost()
    }

    fn go_to_end(&mut self, last: bool) {
        let rows = if last { 0 } else { usize::MAX };
        self.parser.screen_mut().set_scrollback(rows);
    }

    fn about(&self, what: Asked) -> Then {
        Then::Console(AboutConsole {
            number: self.number,
            whom: self.whom.clone(),
            label: self.label.clone(),
            what,
        })
    }
}

impl App {
    pub(crate) fn types_in_the_console(&self) -> bool {
        let types = self.console.as_ref().map(|console| &console.phase) == Some(&Phase::Typing);
        types && !self.is_covered() && !self.bottom.asks()
    }

    pub(crate) fn open_lead(&mut self, of: impl Into<Entry>) {
        let of = of.into();
        let Some(label) = self.name_of(&of) else {
            self.bottom = Bottom::Wrong(match of {
                Entry::Project(of) => is_not_in_nook(&of),
                Entry::Group(_) => say!("The group is gone.").to_owned(),
            });
            return;
        };
        let spaces = self.spaces.spaces_of(&of);
        let checked =
            { spaces.iter() }.try_for_each(|space| self.ensure_same_version(&space.project));
        self.open_console(Whom::Lead(of), label, checked);
    }

    pub(crate) fn open_shell(&mut self, of: ShellOf) {
        let Some(space) = self.spaces.by_project(&of.project) else {
            self.bottom = Bottom::Wrong(is_not_in_nook(&of.project));
            return;
        };
        let label = space.label.clone();
        let checked = self.ensure_same_version(&of.project);
        self.open_console(Whom::Shell(of), label, checked);
    }

    /// That of the chosen task, or of the project if no task is chosen.
    pub(crate) fn open_shell_here(&mut self) {
        let card = self.current_card().filter(|_| !self.list_has_keys());
        let found = card.and_then(|card| self.spaces.find(card));
        let of = match found {
            Some((_, task)) if let Some(why) = task.why_no_terminal() => {
                self.bottom = Bottom::Wrong(why);
                return;
            }
            Some((space, task)) => ShellOf {
                project: space.project.clone(),
                task: Some(task.id),
            },
            None => ShellOf {
                project: self.spaces.shown().project.clone(),
                task: None,
            },
        };
        self.open_shell(of);
    }

    fn open_console(&mut self, whom: Whom, label: String, checked: Result<(), String>) {
        if let Err(why) = checked {
            self.bottom = Bottom::Wrong(why);
            return;
        }
        // There is one way to a terminal at a time. The agent goes on.
        self.close_talk();
        self.console = Some(Box::new(Console::new(whom, label)));
        self.start_program();
    }

    fn start_program(&mut self) {
        let number = self.next_number();
        let Some(console) = &mut self.console else {
            return;
        };
        console.number = number;
        console.phase = Phase::Starting;
        console.parser = empty_terminal();
        console.size = None;
        let then = console.about(Asked::Start);
        self.asks.push(Ask::daemon(
            console.whom.machine(),
            console.whom.start(),
            then,
        ));
    }

    pub(crate) fn console_answered(&mut self, about: AboutConsole, got: Result<Got, String>) {
        let got = match got {
            Ok(Got::Response(response)) => Ok(response),
            Ok(other) => Err(other.unexpected()),
            Err(why) => Err(why),
        };
        let AboutConsole {
            number,
            whom,
            label,
            what,
        } = about;
        let Some(console) = self
            .console
            .as_mut()
            .filter(|console| console.number == number)
        else {
            // The user left, and has to know what became of what they asked for.
            if let (Asked::Start, Err(why)) = (what, got) {
                self.tell(Bottom::Wrong(whom.did_not_start(&label, one_line(&why))));
            }
            return;
        };
        match (what, got) {
            (Asked::Start, Ok(Response::LeadStarted { projects })) => {
                console.projects = projects;
                (console.phase, console.way) = (Phase::Attaching, Way::ToOpen(Try::First));
            }
            (Asked::Start, Ok(Response::TerminalOpened(_))) => {
                (console.phase, console.way) = (Phase::Attaching, Way::ToOpen(Try::First));
            }
            (Asked::Start, got) => {
                let why = why_not(got);
                self.close_console();
                self.tell(Bottom::Wrong(whom.did_not_start(&label, why)));
            }
            (Asked::End, Ok(Response::LeadCleared { .. } | Response::TerminalClosed { .. })) => {
                self.close_console();
                self.tell(Bottom::done(whom.has_ended(&label)));
            }
            (Asked::End, got) => {
                console.is_ending = false;
                let why = why_not(got);
                self.tell(Bottom::Wrong(whom.does_not_end(&why)));
                self.fit_console();
            }
        }
    }

    pub(crate) fn console_session(&mut self, update: Update) {
        let now = self.clock;
        let is_there = self
            .console
            .as_deref()
            .is_some_and(|it| self.is_still_open(it));
        let Some(console) = &mut self.console else {
            return;
        };
        if console.number != update.number || console.phase == Phase::Ended {
            return;
        }
        match update.what {
            What::Message(Response::SessionResized(size)) => {
                let is_back = console.is_lost();
                console.way = Way::Open;
                if is_back {
                    // All that the program printed comes again.
                    console.parser = empty_terminal();
                }
                if console.phase == Phase::Attaching {
                    console.phase = Phase::Typing;
                }
                console.parser.screen_mut().set_size(size.rows, size.cols);
                if is_back {
                    let says = console.whom.is_back().to_owned();
                    self.tell(Bottom::Message(says));
                }
            }
            What::Message(Response::SessionOutput(SessionOutput { bytes })) => {
                console.parser.process(&bytes);
                let copied = console.parser.callbacks_mut().take();
                let may_copy = is_within(console.released_at, COPIES_WITHIN, now);
                if let Some(text) = copied.filter(|_| may_copy)
                    && self.copy(&text)
                    && let Some(console) = &mut self.console
                {
                    console.released_at = None;
                }
            }
            What::Message(Response::SessionCaughtUp) => {}
            What::Message(last @ Response::Error { .. })
                if matches!(console.whom, Whom::Shell(_)) =>
            {
                self.close_console();
                self.tell(Bottom::Wrong(why_not(Ok(last))));
            }
            What::Message(_) if matches!(console.whom, Whom::Shell(_)) => self.shell_is_over(),
            What::Message(last) => {
                console.end();
                if matches!(last, Response::Error { .. }) {
                    self.tell(Bottom::Wrong(why_not(Ok(last))));
                }
            }
            // It ended while there was no way to it, so the daemon knows none anymore.
            What::Lost(_) if matches!(console.way, Way::Opening(_)) && !is_there => {
                self.shell_is_over();
            }
            What::Lost(why) => {
                let is_news = !console.is_lost();
                console.way = Way::Lost(now);
                if is_news {
                    let why = one_line(&why);
                    let says = console.whom.no_way(&why);
                    self.tell(Bottom::Wrong(says));
                }
            }
        }
    }

    /// `false` only for a terminal that its daemon does not have.
    fn is_still_open(&self, console: &Console) -> bool {
        let Whom::Shell(of) = &console.whom else {
            return true;
        };
        let space = self.spaces.by_project(&of.project);
        let live = space.filter(|space| space.link == Link::Live);
        live.is_none_or(|space| match of.task {
            Some(id) => space.live.task(id).is_some_and(|task| task.has_terminal),
            None => space.live.has_terminal(),
        })
    }

    /// The person typed `exit`, or somebody closed it.
    fn shell_is_over(&mut self) {
        let Some(console) = &self.console else {
            return;
        };
        let says = console.whom.has_ended(&console.label);
        self.close_console();
        self.tell(Bottom::Message(says));
    }

    /// Also gives the terminal the size of the area where it is drawn, and tries a lost way again
    /// from time to time.
    pub(crate) fn settle_console(&mut self) {
        let now = self.clock;
        let area = self.hits.text(Place::Agent);
        let Some(console) = &mut self.console else {
            return;
        };
        // Without a daemon, nothing can be asked. The board says once it is back.
        let has_daemon = {
            let spaces = match &console.whom {
                Whom::Lead(of) => self.spaces.spaces_of(of),
                Whom::Shell(of) => self.spaces.by_project(&of.project).into_iter().collect(),
            };
            spaces.iter().any(|space| space.link == Link::Live)
        };
        if let Way::Lost(at) = console.way
            && has_daemon
            && !is_within(Some(at), AGAIN_AFTER, now)
        {
            console.way = Way::ToOpen(Try::Again);
        }
        let size = area.and_then(size_of).or(console.size);
        if let Some(size) = size {
            if let Way::ToOpen(which) = console.way {
                console.way = Way::Opening(which);
                console.size = Some(size);
                self.to_session.push(Command::OpenConsole {
                    number: console.number,
                    whom: console.whom.clone(),
                    size,
                });
            } else if console.way == Way::Open && console.size != Some(size) {
                console.size = Some(size);
                self.to_session.push(Command::Resize(size));
            }
        }
    }

    /// The projects that a lead works in, if they are no longer those of the group. In a terminal,
    /// that the agent works there too.
    pub(crate) fn note_about_console(&self) -> Option<String> {
        let console = self.console.as_ref().filter(|console| console.is_open())?;
        let id = match &console.whom {
            Whom::Lead(Entry::Group(id)) => id,
            Whom::Lead(Entry::Project(_)) => return None,
            Whom::Shell(of) => {
                let task = self.spaces.by_project(&of.project)?.live.task(of.task?)?;
                return agent_works(task.state).then(|| agent_works_too().to_owned());
            }
        };
        let now = self.spaces.group(id)?.members.iter().map(|it| &it.name);
        if now.eq(&console.projects) {
            return None;
        }
        let names = console.projects.iter().map(|name| {
            let project = ProjectKey {
                machine: id.machine,
                name: name.clone(),
            };
            let label = self.name_of(&Entry::Project(project));
            one_line(&label.unwrap_or_else(|| name.to_string()))
        });
        let names = list(names);
        Some(say!(
            "The group changed after its start with {names}",
            names
        ))
    }

    /// Closes the window of what is gone, and says so. Its label can have changed too.
    pub(crate) fn fit_console(&mut self) {
        let Some(whom) = self.console.as_ref().map(|console| console.whom.clone()) else {
            return;
        };
        let label = match &whom {
            Whom::Lead(of) => self.name_of(of),
            Whom::Shell(of) => { self.spaces.by_project(&of.project) }
                .filter(|space| of.task.is_none_or(|id| space.live.task(id).is_some()))
                .map(|space| space.label.clone()),
        };
        let Some(console) = &mut self.console else {
            return;
        };
        if let Some(label) = label {
            console.label = label;
            return;
        }
        if console.is_ending {
            // What is said about its end is said only once.
            return;
        }
        let says = whom.is_gone_with(&console.label);
        self.close_console();
        self.tell(Bottom::Message(says));
    }

    fn close_console(&mut self) {
        self.console = None;
        self.to_session.push(Command::Close);
    }

    pub(crate) fn leave_console(&mut self) {
        let Some(console) = &self.console else {
            return;
        };
        if console.is_ending {
            // What the answer says is said only once.
            self.bottom = Bottom::Message(console.whom.wait_for_the_end().to_owned());
            return;
        }
        if console.phase == Phase::Ended {
            self.close_console();
            return;
        }
        let (whom, says) = (
            console.whom.clone(),
            console.whom.is_still_there(&console.label),
        );
        // The window behind it has the keys then.
        self.close_console();
        let goes_back = match &whom {
            Whom::Lead(_) => self.goes_back_to_the_lead(),
            Whom::Shell(of) => self.goes_back_to_the_shell(of),
        };
        let says = nook_words::sentences([Some(says), goes_back].into_iter().flatten());
        self.bottom = Bottom::Message(says);
    }

    fn goes_back_to_the_lead(&self) -> Option<String> {
        let keys = self.keys();
        let goes_back = say!("goes back to it.");
        match key_of(&keys, KeyAction::Talk) {
            key if !key.is_empty() => Some(format!("{key} {goes_back}")),
            // `:talk` is about the agent of a task.
            _ if key_of(&keys.on(Window::Projects), KeyAction::Talk).is_empty() => None,
            _ => Some(in_the_list(&keys, KeyAction::Talk, goes_back)),
        }
    }

    fn goes_back_to_the_shell(&self, of: &ShellOf) -> Option<String> {
        let key = self.key_of_shell(of)?;
        Some(format!("{key} {}", say!("goes back to it.")))
    }

    /// `None` if no key opens this one from the window in front.
    pub(crate) fn key_of_shell(&self, of: &ShellOf) -> Option<String> {
        let chosen = self
            .current_card()
            .and_then(|card| self.spaces.find(card))
            .map(|(space, task)| ShellOf {
                project: space.project.clone(),
                task: Some(task.id),
            });
        let shown = ShellOf {
            project: self.spaces.shown().project.clone(),
            task: None,
        };
        let is_group = self.spaces.shown_group().is_some();
        let (is_chosen, is_shown) = (chosen.as_ref() == Some(of), shown == *of);
        let action = match self.in_front() {
            Screen::Board if is_chosen => KeyAction::TerminalOfTask,
            Screen::Board if is_shown => KeyAction::TerminalOfProject,
            Screen::Projects if is_shown && !is_group => KeyAction::Terminal,
            Screen::Details | Screen::Talk | Screen::Ended if is_chosen => KeyAction::Terminal,
            _ => return None,
        };
        let key = key_of(&self.keys(), action);
        (!key.is_empty()).then_some(key)
    }

    fn type_to_program(&mut self, bytes: Vec<u8>) {
        let Some(console) = self.console.as_mut().filter(|_| !bytes.is_empty()) else {
            return;
        };
        if console.is_lost() {
            self.bottom = Bottom::Wrong(console.whom.was_not_told().to_owned());
            return;
        }
        console.parser.screen_mut().set_scrollback(0);
        self.to_session.push(Command::Type(bytes));
    }

    pub(crate) fn console_event(&mut self, event: &Event) -> bool {
        if !self.types_in_the_console() {
            return false;
        }
        let Some(console) = &mut self.console else {
            return false;
        };
        let typed = match typed(event, console.parser.screen()) {
            Typed::Mouse => return false,
            Typed::Nothing => return true,
            typed => typed,
        };
        console.released_at = None;
        self.bottom = typed.says(console.whom.was_interrupted());
        match typed {
            Typed::Stop => console.phase = Phase::Beside,
            Typed::Bytes { bytes, .. } => self.type_to_program(bytes),
            Typed::OtherScript | Typed::Mouse | Typed::Nothing => {}
        }
        true
    }

    fn go_on_in_console(&mut self) {
        let Some(console) = self.console.as_mut().filter(|console| !console.is_ending) else {
            return;
        };
        match console.phase {
            Phase::Beside => console.phase = Phase::Typing,
            Phase::Ended => self.start_program(),
            // It opens by itself.
            Phase::Starting | Phase::Attaching | Phase::Typing => {}
        }
    }

    /// Only for what cannot be changed.
    pub(crate) fn console_control(&mut self, code: KeyCode) {
        let Some(console) = &mut self.console else {
            return;
        };
        match code {
            // The button for it was clicked.
            KeyCode::Char('g') if console.phase == Phase::Typing => console.phase = Phase::Beside,
            KeyCode::Char('g') if console.phase == Phase::Beside => {
                let bytes = encode::key(control('g'), console.parser.screen());
                let says = console.whom.got_ctrl_g();
                self.go_on_in_console();
                self.bottom = Bottom::done(says);
                self.type_to_program(bytes);
            }
            _ => {}
        }
    }

    /// Only for what cannot be changed.
    pub(crate) fn console_key(&mut self, code: KeyCode) {
        let Some(console) = &self.console else {
            return;
        };
        match code {
            // While the user types, only what was clicked comes here.
            KeyCode::Enter if console.phase == Phase::Typing => {
                let bytes = encode::key(code.into(), console.parser.screen());
                self.type_to_program(bytes);
            }
            KeyCode::Esc => self.leave_console(),
            code => self.other_key(code),
        }
    }

    pub(crate) fn console_does(&mut self, action: KeyAction) -> bool {
        let Some(console) = &mut self.console else {
            return false;
        };
        let half = console.size.map_or(0, |size| size.rows.get() / 2);
        let half = isize::try_from(half).unwrap_or(1);
        match action {
            KeyAction::Back => self.leave_console(),
            KeyAction::Up => scroll_back(console.parser.screen_mut(), 1),
            KeyAction::Down => scroll_back(console.parser.screen_mut(), -1),
            KeyAction::HalfUp => scroll_back(console.parser.screen_mut(), half),
            KeyAction::HalfDown => scroll_back(console.parser.screen_mut(), -half),
            // The second `g` of `g g` changes nothing.
            KeyAction::First => console.go_to_end(false),
            KeyAction::Last => console.go_to_end(true),
            KeyAction::Talk | KeyAction::Terminal | KeyAction::Open => self.go_on_in_console(),
            KeyAction::Clear | KeyAction::CloseTerminal => self.end_program(),
            _ => return false,
        }
        true
    }

    fn end_program(&mut self) {
        let Some(console) = &mut self.console else {
            return;
        };
        if console.is_ending {
            return;
        }
        if matches!(console.phase, Phase::Starting | Phase::Attaching) {
            self.bottom = Bottom::Message(console.whom.has_not_started().to_owned());
            return;
        }
        console.is_ending = true;
        let then = console.about(Asked::End);
        self.asks.push(Ask::daemon(
            console.whom.machine(),
            console.whom.end(),
            then,
        ));
    }

    pub(crate) fn console_mouse(&mut self, mouse: MouseEvent, area: Rect) {
        let typing = self.types_in_the_console();
        let Some(console) = &mut self.console else {
            return;
        };
        let is_click = mouse.kind == MouseEventKind::Down(MouseButton::Left);
        if is_click && console.phase == Phase::Beside && !console.is_ending {
            console.phase = Phase::Typing;
        }
        let is_release = mouse.kind == MouseEventKind::Up(MouseButton::Left);
        if is_release && typing && console.has_the_mouse() {
            console.released_at = Some(self.clock);
        }
        if let Some(bytes) = moused(console.parser.screen_mut(), mouse, area, typing) {
            self.type_to_program(bytes);
        }
    }
}

fn is_not_in_nook(project: &ProjectKey) -> String {
    say!(
        "The project {name} is not in nook anymore.",
        name = project.name
    )
}

fn why_not(got: Result<Response, String>) -> String {
    let why = got.map_or_else(|why| why, |other| Got::Response(other).unexpected());
    one_line(&why)
}

#[cfg(test)]
mod tests;
