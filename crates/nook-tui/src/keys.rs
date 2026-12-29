//! The keys that a person can change, as they are in use: what each does, and how a text names it.
//! Which there are is said by the table of the [core](KeyAction).

use nook_core::ui_settings::{Code, Key, KeyAction, Keys, Screen, Window};
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

#[cfg(test)]
use nook_core::ui_settings::Sequence;

use crate::action::Action;
use crate::app::{App, Bottom, LeaveKey};
use crate::field::Field;
use crate::form::Purpose;
use crate::input::Top;
use crate::kept::KeptView;
use crate::then::of_key;

/// How many cards `half_down` and `half_up` move.
const CARDS: isize = 3;

/// What a click or an entry of the list of keys does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Press {
    /// The same as this key, which cannot be changed.
    Key(KeyEvent),
    /// This, also if it has no key.
    Do(KeyAction),
}

impl From<KeyEvent> for Press {
    fn from(key: KeyEvent) -> Self {
        Self::Key(key)
    }
}

impl From<KeyCode> for Press {
    fn from(code: KeyCode) -> Self {
        Self::Key(code.into())
    }
}

/// `event` as the file would name it, if it could.
pub(crate) fn named(event: KeyEvent) -> Option<Key> {
    let holds = |modifiers| event.modifiers.intersects(modifiers);
    let (ctrl, alt) = (holds(KeyModifiers::CONTROL), holds(KeyModifiers::ALT));
    let code = match event.code {
        KeyCode::Char(char) => Code::Char(char),
        KeyCode::F(number) => Code::F(number),
        KeyCode::Enter => Code::Named("enter"),
        KeyCode::Tab | KeyCode::BackTab => Code::Named("tab"),
        KeyCode::Backspace => Code::Named("backspace"),
        KeyCode::Delete => Code::Named("delete"),
        KeyCode::Insert => Code::Named("insert"),
        KeyCode::Home => Code::Named("home"),
        KeyCode::End => Code::Named("end"),
        KeyCode::PageUp => Code::Named("pageup"),
        KeyCode::PageDown => Code::Named("pagedown"),
        KeyCode::Up => Code::Named("up"),
        KeyCode::Down => Code::Named("down"),
        KeyCode::Left => Code::Named("left"),
        KeyCode::Right => Code::Named("right"),
        _ => return None,
    };
    // Shift alone makes another key only of `tab`. A letter is a capital one already.
    let counts = ctrl || alt || event.code == KeyCode::Tab;
    Some(Key {
        code,
        ctrl,
        alt,
        shift: event.code == KeyCode::BackTab || counts && holds(KeyModifiers::SHIFT),
        cmd: [KeyModifiers::SUPER, KeyModifiers::HYPER, KeyModifiers::META]
            .into_iter()
            .any(holds),
    })
}

/// Whether `event` is a key of `action`, and not only the first of two.
pub(crate) fn has(keys: &Keys, action: KeyAction, event: KeyEvent) -> bool {
    named(event).is_some_and(|key| keys.of(action).contains(&key.into()))
}

/// What does `action` after `:`, if that can be typed.
fn command(action: KeyAction) -> Option<&'static str> {
    match action {
        KeyAction::Help => Some("help"),
        KeyAction::Closed => Some("closed"),
        KeyAction::New => Some("new"),
        KeyAction::Talk | KeyAction::TalkToTask => Some("talk"),
        KeyAction::IssueFromNote => Some("issue"),
        KeyAction::Behind => Some("behind"),
        KeyAction::Recheck => Some(Action::Recheck.name()),
        _ => {
            let mut all = Action::ALL.into_iter();
            all.find(|it| it.key() == action).map(Action::name)
        }
    }
}

/// The first key of `action`, for a button. Empty if it has none.
pub(crate) fn label(keys: &Keys, action: KeyAction) -> String {
    let key = keys.of(action).first();
    let key = key.map_or_else(String::new, ToString::to_string);
    if action == KeyAction::First && key.len() == 1 {
        // Pressed once is enough, but `gg` is what people know.
        return key.repeat(2);
    }
    key
}

/// The [`label`] of `action` in a conversation, where the user stops typing first if they are.
pub(crate) fn after_typing(keys: &Keys, action: KeyAction, is_typing: bool) -> String {
    match label(keys, action) {
        key if is_typing && !key.is_empty() => format!("ctrl+g {key}"),
        key => key,
    }
}

/// The [`label`] of `action` for a text that has to say something: without a key, what else does it.
pub(crate) fn name(keys: &Keys, action: KeyAction) -> String {
    let key = label(keys, action);
    // `:talk` is about the agent of a task.
    let has_task = !matches!(keys.window(), Window::Projects | Window::Lead);
    match command(action).filter(|_| has_task || action != KeyAction::Talk) {
        _ if !key.is_empty() => key,
        // It leaves nook on every screen.
        _ if action == KeyAction::Leave => "ctrl+c".to_owned(),
        Some(command) => format!(":{command}"),
        // The list of keys still has it.
        None => match keys.of(KeyAction::Menu).first() {
            Some(menu) => format!("an entry after {menu}"),
            None => "no key".to_owned(),
        },
    }
}

/// The keys of two actions that belong together, such as `ctrl+j/k`.
pub(crate) fn pair(keys: &Keys, first: KeyAction, second: KeyAction) -> String {
    let [first, second] = [first, second].map(|action| name(keys, action));
    let is_two = first.contains(' ') || second.contains(' ');
    match (first.strip_prefix("ctrl+"), second.strip_prefix("ctrl+")) {
        _ if is_two => format!("{first}, {second}"),
        (Some(_), Some(second)) => format!("{first}/{second}"),
        _ => format!("{first} {second}"),
    }
}

/// Which keys do `action` of the list of projects from the board, as the beginning of a sentence
/// that says what it `does`.
pub(crate) fn in_the_list(keys: &Keys, action: KeyAction, does: &str) -> String {
    let key = name(&keys.on(Window::Projects), action);
    match label(&keys.on(Window::Board), KeyAction::Projects) {
        to if to.is_empty() => format!("In the list of projects, {key} {does}"),
        to => format!("{to} and then {key} {does}"),
    }
}

/// The key that goes on in an open conversation, which two actions do there.
pub(crate) fn goes_on(keys: &Keys) -> String {
    match label(keys, KeyAction::Talk) {
        key if key.is_empty() => name(keys, KeyAction::Open),
        key => key,
    }
}

/// What the keys of two actions that only move do, for the last row. Empty if one has no key.
pub(crate) fn moving(keys: &Keys, both: [KeyAction; 2], does: &str) -> String {
    match both.map(|action| keys.of(action).first()) {
        [Some(first), Some(second)] => format!("{first} {second} {does}"),
        _ => String::new(),
    }
}

/// What the keys that only move do, with the one that finds after them if it has one.
pub(crate) fn with_find(keys: &Keys, moves: &[String]) -> String {
    let find = match label(keys, KeyAction::Find) {
        key if key.is_empty() => key,
        key => format!("{key} find"),
    };
    let mut all = moves.to_vec();
    all.push(find);
    all.retain(|it| !it.is_empty());
    all.join("  ")
}

/// `text` with the key of each action that it has in angle brackets, such as `<approve>`, or the
/// [`pair`] of two, such as `<half_down/half_up>`. One such as `<board.talk>` is that of a window,
/// whichever `keys` are.
pub(crate) fn fill(keys: &Keys, text: &str) -> String {
    let mut parts = text.split('<');
    let mut filled = parts.next().unwrap_or_default().to_owned();
    for part in parts {
        let (verbs, after) = part.split_once('>').unwrap_or((part, ""));
        let (of, verbs) = verbs.split_once('.').unwrap_or(("", verbs));
        let of = Window::ALL.into_iter().find(|window| window.name() == of);
        let keys = &of.map_or_else(|| keys.clone(), |window| keys.on(window));
        let mut actions = verbs.split('/').filter_map(KeyAction::named);
        filled += &match (actions.next(), actions.next()) {
            (Some(first), Some(second)) => pair(keys, first, second),
            (Some(action), None) => name(keys, action),
            (None, _) => String::new(),
        };
        filled += after;
    }
    filled
}

impl App {
    /// What is in front, below a dialog or a field if one is open.
    pub(crate) fn in_front(&self) -> Screen {
        match &self.talk {
            _ if self.lead.is_some() => Screen::Lead,
            _ if self.list_has_keys() => Screen::Projects,
            Some(talk) if talk.is_open() => Screen::Talk,
            Some(_) => Screen::Ended,
            None if self.details.is_some() => Screen::Details,
            None if self.closed.is_some() => Screen::Closed,
            None => Screen::Board,
        }
    }

    /// The screen that has the keys, if none of a dialog or a field is above it.
    pub(crate) fn screen(&self) -> Option<Screen> {
        let has_keys = matches!(
            self.top(),
            Top::Board | Top::Details | Top::Closed | Top::Lead | Top::Projects | Top::Talk
        );
        has_keys.then(|| self.in_front())
    }

    /// The keys in use where the user is.
    pub(crate) fn keys(&self) -> Keys {
        self.settings.keys().on(self.in_front().window())
    }

    /// What the key `event` alone does here, if that is something that can have another key.
    pub(crate) fn action_of(&self, event: KeyEvent) -> Option<KeyAction> {
        let (key, screen) = (named(event)?, self.screen()?);
        if self.types_to_the_lead() {
            // Only a click comes here then, on a button for a key of the lead.
            return None;
        }
        let searches = self.searches_on(screen);
        let does = |screen| self.settings.keys().action(screen, key, searches);
        let action = match screen {
            // While an agent works, one about the result says why nothing can be decided yet.
            Screen::Talk => does(screen).or_else(|| does(Screen::Ended)),
            _ => does(screen),
        }?;
        self.counts_on(screen, action).then_some(action)
    }

    /// What can follow the key `first` on `screen`, each with what it does then.
    pub(crate) fn after(&self, screen: Screen, first: Key) -> Vec<(Key, KeyAction)> {
        let (keys, searches) = (self.settings.keys(), self.searches_on(screen));
        let mut all = keys.after(screen, first, searches);
        // The same as for one key. What `first` does alone while the agent works comes before.
        if screen == Screen::Talk
            && all.is_empty()
            && keys.action(screen, first, searches).is_none()
        {
            all = keys.after(Screen::Ended, first, searches);
        }
        all.retain(|(_, action)| self.counts_on(screen, *action));
        all
    }

    /// The conversation that is read, if `screen` shows it.
    fn kept_on(&self, screen: Screen) -> Option<&KeptView> {
        self.kept().filter(|_| screen == Screen::Closed)
    }

    fn searches_on(&self, screen: Screen) -> bool {
        match (self.kept_on(screen), &self.details) {
            (Some(view), _) => view.search.is_some(),
            (None, Some(details)) => details.search.is_some(),
            (None, None) => self.search.is_some(),
        }
    }

    fn counts_on(&self, screen: Screen, action: KeyAction) -> bool {
        let kept = self.kept_on(screen);
        kept.is_none_or(|view| Self::works_in_kept(view, action))
    }

    /// Does what was clicked or chosen in the list of keys.
    pub(crate) fn press(&mut self, press: Press) {
        match press {
            Press::Key(key) => self.key(key),
            // What is behind the list of projects can still be clicked, and does nothing then.
            Press::Do(action) if self.screen().is_some_and(|it| it.window().has(action)) => {
                self.bottom = Bottom::Keys;
                self.perform(action);
            }
            Press::Do(_) => {}
        }
    }

    /// Does `action` on the screen that has the keys.
    pub(crate) fn perform(&mut self, action: KeyAction) {
        let is_done = match self.in_front() {
            Screen::Board => false,
            Screen::Details => self.details_does(action),
            Screen::Closed => self.closed_does(action),
            Screen::Talk | Screen::Ended => self.talk_does(action),
            Screen::Lead => self.lead_does(action),
            Screen::Projects => self.projects_does(action),
        };
        if is_done {
            return;
        }
        match action {
            KeyAction::Menu => self.open_menu(),
            KeyAction::Help => self.open_help(),
            // Without a key of its own, only `ctrl+c` can answer the question.
            KeyAction::Leave if self.keys().of(action).is_empty() => {
                self.bottom = Bottom::Leave(LeaveKey::CtrlC);
            }
            KeyAction::Leave => self.bottom = Bottom::Leave(LeaveKey::Q),
            KeyAction::Open => self.open_details(),
            KeyAction::Down => self.step(1),
            KeyAction::Up => self.step(-1),
            KeyAction::Left => {
                if !self.sideways(false) {
                    self.give_the_list_the_keys();
                }
            }
            KeyAction::Right => {
                self.sideways(true);
            }
            KeyAction::First => self.step(isize::MIN),
            KeyAction::Last => self.step(isize::MAX),
            KeyAction::HalfDown => self.step(CARDS),
            KeyAction::HalfUp => self.step(-CARDS),
            KeyAction::NextNeeding => self.next_waiting(true),
            KeyAction::PreviousNeeding => self.next_waiting(false),
            KeyAction::Projects => self.go_to_the_list_or_back(),
            KeyAction::NextProject => self.show_next_project(1),
            KeyAction::PreviousProject => self.show_next_project(-1),
            KeyAction::SwitchList if self.list_has_keys() => self.hide_the_list(),
            KeyAction::SwitchList => self.switch_the_list(),
            KeyAction::Closed if self.closed.is_some() => self.closed = None,
            KeyAction::Closed => self.open_closed(),
            KeyAction::Usage => self.open_usage(),
            KeyAction::WaitingIssues => self.open_waiting_issues(),
            KeyAction::ReadIssues => self.read_issues_now(),
            KeyAction::Find => self.bottom = Bottom::Find(Field::line()),
            KeyAction::NextMatch => self.find_next(true),
            KeyAction::PreviousMatch => self.find_next(false),
            KeyAction::New => self.open_form(Purpose::New, "", ""),
            KeyAction::Command => {
                self.bottom = Bottom::Command(Field::line());
                self.command_for = self.current_card();
            }
            KeyAction::Talk if self.top() == Top::Board => self.ask_who_to_talk_to(),
            KeyAction::Talk | KeyAction::Fix if self.talk_takes(action) => {}
            KeyAction::Talk => self.talk_to_current(),
            KeyAction::TalkToTask | KeyAction::TalkToProject | KeyAction::TalkToGroup => {
                self.talk_to(self.who_is_there(), action);
            }
            KeyAction::Asked => self.show_asked(),
            KeyAction::Page => self.open_page(),
            KeyAction::Number => self.show_current_number(),
            KeyAction::IssueFromNote => self.offer_issue_from_chosen_note(),
            KeyAction::Behind => self.show_behind(),
            KeyAction::Approve
            | KeyAction::Reject
            | KeyAction::Stop
            | KeyAction::Change
            | KeyAction::Fix
            | KeyAction::Resume
            | KeyAction::Retry
            | KeyAction::Prompt
            | KeyAction::Update
            | KeyAction::Recheck
            | KeyAction::PullRequest
            | KeyAction::Merge
            | KeyAction::ClosePullRequest
            | KeyAction::Drop => {
                let live = &self.spaces.shown().live;
                let overview = self.current().and_then(|id| live.task(id));
                let needs_you = overview.and_then(|it| self.needs_you(it));
                if let Some(action) = of_key(action, overview, needs_you) {
                    self.act(action, "");
                }
            }
            // Only a window does these, and not in each of its states.
            KeyAction::Back
            | KeyAction::OtherOutput
            | KeyAction::OtherPart
            | KeyAction::Decided
            | KeyAction::Finish
            | KeyAction::Clear
            | KeyAction::AddProject
            | KeyAction::EditProject
            | KeyAction::StopProject
            | KeyAction::AllowRetries
            | KeyAction::Fold
            | KeyAction::RemoveProject => {}
        }
    }
}

/// What a terminal sends for `key`.
#[cfg(test)]
pub(crate) fn event_of(key: Key) -> KeyEvent {
    let code = match key.code {
        Code::Char(char) => KeyCode::Char(char),
        Code::F(number) => KeyCode::F(number),
        Code::Named("enter") => KeyCode::Enter,
        Code::Named("tab") if key.shift => KeyCode::BackTab,
        Code::Named("tab") => KeyCode::Tab,
        Code::Named("backspace") => KeyCode::Backspace,
        Code::Named("delete") => KeyCode::Delete,
        Code::Named("insert") => KeyCode::Insert,
        Code::Named("home") => KeyCode::Home,
        Code::Named("end") => KeyCode::End,
        Code::Named("pageup") => KeyCode::PageUp,
        Code::Named("pagedown") => KeyCode::PageDown,
        Code::Named("up") => KeyCode::Up,
        Code::Named("down") => KeyCode::Down,
        Code::Named("left") => KeyCode::Left,
        Code::Named("right") => KeyCode::Right,
        Code::Named(name) => panic!("no terminal sends {name}"),
    };
    let mut modifiers = KeyModifiers::empty();
    modifiers.set(KeyModifiers::CONTROL, key.ctrl);
    modifiers.set(KeyModifiers::ALT, key.alt);
    KeyEvent::new(code, modifiers)
}

/// What a terminal sends for one key or two.
#[cfg(test)]
pub(crate) fn events_of(keys: Sequence) -> Vec<KeyEvent> {
    let all = std::iter::once(keys.first).chain(keys.then);
    all.map(event_of).collect()
}

/// The default key of `action`, or the second one of two.
#[cfg(test)]
pub(crate) fn default_of(action: KeyAction) -> KeyEvent {
    *events_of(Keys::default().of(action)[0]).last().unwrap()
}

/// The default key of something that is done to a task.
#[cfg(test)]
pub(crate) fn letter(action: Action) -> char {
    default_of(action.key()).code.as_char().unwrap()
}

/// What is pressed for the same as `press`, with the default keys.
#[cfg(test)]
pub(crate) fn pressed(press: Press) -> KeyEvent {
    match press {
        Press::Key(key) => key,
        Press::Do(action) => default_of(action),
    }
}

/// The action with `default` as its key, for a test that presses it on any screen.
#[cfg(test)]
pub(crate) fn action_with(default: char) -> KeyAction {
    let key = KeyEvent::from(KeyCode::Char(default));
    let mut all = KeyAction::ALL.iter().copied();
    all.find(|&it| it != KeyAction::NextMatch && has(&Keys::default(), it, key))
        .unwrap()
}

#[cfg(test)]
mod tests;
