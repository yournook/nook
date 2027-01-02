use nook_protocol::board::Group;
use nook_words::say;
use unicode_normalization::UnicodeNormalization;

use crate::action::Action;
use crate::app::{App, Bottom, LeaveKey};
use crate::details::{Details, Pane};
use crate::field::Typed;
use crate::form::Purpose;
use crate::help::Topic;
use crate::keys::{self, Press};
use crate::project_form::Change;
use crate::project_group::{Card, Digits};
use crate::select::Place;
use crate::ui::Does;
use nook_client::ui_settings::KeyAction;

use ratatui::crossterm::event::{
    Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use ratatui::layout::{Position, Rect};

fn escape_hint() -> &'static str {
    say!("Press <leave> twice to leave nook. The tasks keep running.")
}

pub(crate) const WHEEL_ROWS: isize = 3;

pub(crate) fn letter_hint() -> &'static str {
    say!("The keys are English letters. Switch the input to English.")
}

/// What comes first is above what comes after it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Top {
    Help(Topic),
    Usage,
    NewVersion,
    Settings,
    Agree,
    Form,
    ProjectForm,
    NewProject,
    Menu,
    /// The first of two keys.
    Waits,
    /// Also over the list of projects.
    Lead,
    Projects,
    Field,
    Talk,
    Details,
    Closed,
    Board,
}

impl App {
    pub(crate) fn event(&mut self, event: Event) {
        match event {
            Event::FocusGained => self.notifier.has_focus = Some(true),
            Event::FocusLost => self.notifier.has_focus = Some(false),
            _ => {}
        }
        if matches!(event, Event::Key(_) | Event::Paste(_)) {
            self.new_version.last_input = Some(self.clock);
        }
        self.forget_what_was_sent(&event);
        if self.ends_selection(&event) || self.sign_in_event(&event) || self.talk_event(&event) {
            return;
        }
        match event {
            // An `enter` that is held does not confirm the dialog that it opened.
            Event::Key(key)
                if key.kind == KeyEventKind::Repeat
                    && key.code == KeyCode::Enter
                    && key.modifiers.is_empty() => {}
            Event::Key(key) if matches!(key.kind, KeyEventKind::Press | KeyEventKind::Repeat) => {
                self.key(key);
            }
            Event::Mouse(mouse) => self.mouse(mouse),
            Event::Paste(text) => self.paste(&text),
            Event::Key(_) | Event::FocusGained | Event::FocusLost | Event::Resize(..) => {}
        }
        self.say_what_waited();
        self.settle_details();
    }

    /// An answer that comes after the user went on closes nothing behind what they do now.
    fn forget_what_was_sent(&mut self, event: &Event) {
        let does_something = match event {
            Event::Key(key) => key.kind != KeyEventKind::Release,
            Event::Mouse(mouse) => !matches!(
                mouse.kind,
                MouseEventKind::Moved | MouseEventKind::Drag(_) | MouseEventKind::Up(_)
            ),
            Event::Paste(_) => true,
            Event::FocusGained | Event::FocusLost | Event::Resize(..) => false,
        };
        let open = self.form.as_ref().map(|form| form.number);
        if let Some(details) = self.details.as_mut().filter(|_| does_something) {
            // The key that closes the dialog is not yet something else.
            details.sent.take_if(|sent| Some(sent.form) != open);
        }
    }

    pub(crate) fn top(&self) -> Top {
        if let Some(topic) = self.help {
            return Top::Help(topic);
        }
        match self.bottom {
            _ if self.shows_usage.is_some() => Top::Usage,
            _ if self.new_version.dialog.is_open() => Top::NewVersion,
            _ if self.settings_window.open.is_some() => Top::Settings,
            _ if self.agree.is_some() => Top::Agree,
            _ if self.form.is_some() => Top::Form,
            _ if self.project_form.is_some() => Top::ProjectForm,
            _ if self.new_project.is_some() => Top::NewProject,
            _ if self.menu.is_some() => Top::Menu,
            Bottom::Waits(_) => Top::Waits,
            _ if self.lead.is_some() => Top::Lead,
            _ if self.list_has_keys() => Top::Projects,
            Bottom::Find(_) | Bottom::Command(_) => Top::Field,
            _ if self.talk.is_some() => Top::Talk,
            _ if self.details.is_some() => Top::Details,
            _ if self.closed.is_some() => Top::Closed,
            _ => Top::Board,
        }
    }

    pub(crate) fn key(&mut self, mut key: KeyEvent) {
        let control = key.modifiers == KeyModifiers::CONTROL;
        let digits = self.take_digits(control);
        let has_field = self.has_dialog()
            || self.account_dialog.question.is_some()
            || self.types_in_settings()
            || matches!(self.bottom, Bottom::Find(_) | Bottom::Command(_));
        let types = has_field && self.new_project.is_none();
        if !types {
            key.code = half_width(key.code);
        }
        if digits.is_none() || !matches!(key.code, KeyCode::Char('0'..='9')) {
            // The user stays on a board that they may only have passed until now.
            self.look_at_the_board();
        }
        let modified = !key.modifiers.difference(KeyModifiers::SHIFT).is_empty();
        let pressed = match key.code {
            KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                Some(LeaveKey::CtrlC)
            }
            _ if self.action_of(key) == Some(KeyAction::Leave) => Some(LeaveKey::Q),
            _ => None,
        };
        let leaves = self.bottom == Bottom::Leave(LeaveKey::Q);
        if let Bottom::Leave(asked) = self.bottom {
            // The file can take the key away while the question is there, which names `ctrl+c` then.
            let has_key = !self.keys().of(KeyAction::Leave).is_empty();
            let asked = if has_key { asked } else { LeaveKey::CtrlC };
            if pressed == Some(asked) {
                self.leave = true;
                return;
            }
            self.bottom = Bottom::Keys;
            let keeps_what_is_open = self.is_covered() && self.menu.is_none();
            if key.code == KeyCode::Esc && keeps_what_is_open {
                // It only takes the question back, and keeps what was written.
                return;
            }
        }
        if pressed == Some(LeaveKey::CtrlC) {
            self.bottom = Bottom::Leave(LeaveKey::CtrlC);
            return;
        }
        if self.top() == Top::Menu && self.menu_key(key) {
            return;
        }
        // Another key closed the list of keys, and is for what was behind it.
        let top = self.top();
        if let Some(first) = self.begins(key, leaves) {
            self.bottom = Bottom::Waits(first);
            return;
        }
        let action = self.action_of(key);
        let before = if top == Top::Field {
            None
        } else {
            Some(std::mem::replace(&mut self.bottom, Bottom::Keys))
        };
        if let Some(action) = action {
            return self.perform(action);
        }
        // With exact keys, `ctrl+c` on a Russian keyboard is a letter of its script too.
        let other_script = matches!(key.code, KeyCode::Char(char) if !char.is_ascii());
        let modified = modified && !other_script;
        match top {
            Top::Help(topic) => self.help_key(topic, key),
            Top::Usage => self.usage_key(key),
            Top::NewVersion => self.new_version_key(key),
            Top::Settings => self.settings_key(key),
            Top::Agree => self.agree_key(key),
            Top::Form => self.form_key(key),
            Top::ProjectForm => self.project_form_key(key),
            Top::NewProject => self.new_project_key(key),
            Top::Waits => {
                if let Some(Bottom::Waits(first)) = before {
                    self.second_key(first, key);
                }
            }
            Top::Projects | Top::Board if modified && control => {
                self.projects_control(key.code, digits);
            }
            Top::Projects => self.projects_key(key, digits),
            Top::Field => self.field_key(key),
            Top::Lead if modified && control => self.lead_control(key.code),
            Top::Talk if modified && control => self.talk_control(key.code),
            _ if modified => {}
            Top::Lead => self.lead_key(key.code),
            Top::Talk => self.talk_key(key.code),
            Top::Details => self.details_key(key.code),
            Top::Closed => self.closed_key(key.code),
            Top::Menu | Top::Board => self.board_key(key, digits),
        }
    }

    /// `typed` are the digits that came just before.
    fn board_key(&mut self, key: KeyEvent, typed: Option<Digits>) {
        match key.code {
            KeyCode::Esc if self.search.is_some() => self.search = None,
            KeyCode::Esc => {
                let hint = keys::fill(self.settings.keys(), escape_hint());
                self.bottom = Bottom::Message(hint);
            }
            KeyCode::Char(digit @ '0'..='9') => self.number_on_the_board(typed, digit),
            code => self.other_key(code),
        }
    }

    /// If it is a letter of another script, the user may not know why it does nothing.
    pub(crate) fn other_key(&mut self, code: KeyCode) {
        if matches!(code, KeyCode::Char(char) if !char.is_ascii()) {
            self.bottom = Bottom::Wrong(letter_hint().to_owned());
        }
    }

    fn details_key(&mut self, code: KeyCode) {
        let Some(details) = &mut self.details else {
            return;
        };
        match code {
            KeyCode::Esc if details.search.is_some() => details.search = None,
            KeyCode::Esc => self.perform(KeyAction::Back),
            code => self.other_key(code),
        }
    }

    pub(crate) fn details_does(&mut self, action: KeyAction) -> bool {
        if self.line_does(action) || self.review_does(action) {
            return true;
        }
        let reads = { self.details.as_ref() }.is_some_and(|details| details.pane == Pane::Text);
        if action == KeyAction::Open && (reads && self.show_next_reason() || self.follow_item()) {
            return true;
        }
        let Some(details) = &mut self.details else {
            return false;
        };
        match action {
            KeyAction::Back if reads => details.pane = Pane::List,
            KeyAction::Back => self.leave_details(),
            KeyAction::Down => details.move_by(1),
            KeyAction::Up => details.move_by(-1),
            // The second `g` of `g g` changes nothing.
            KeyAction::First => details.move_to_end(false),
            KeyAction::Last => details.move_to_end(true),
            KeyAction::HalfDown | KeyAction::HalfUp => {
                if let Some(pager) = details.pager() {
                    pager.half_page(action == KeyAction::HalfDown);
                }
            }
            KeyAction::Right | KeyAction::Open => details.pane = Pane::Text,
            KeyAction::Left => details.pane = Pane::List,
            KeyAction::OtherOutput => details.switch_stream(),
            _ => return false,
        }
        true
    }

    /// Returns whether that was for the line of a note, which the person may be choosing.
    fn line_does(&mut self, action: KeyAction) -> bool {
        match action {
            KeyAction::NoteLine => self.note_line(),
            KeyAction::SettleNote => self.settle_line_note(),
            _ => {
                let Some(pager) = self.details.as_mut().and_then(Details::choosing) else {
                    return false;
                };
                match action {
                    KeyAction::Open => self.note_line(),
                    KeyAction::Back => pager.stop_choosing(),
                    KeyAction::Down => pager.step_line(true),
                    KeyAction::Up => pager.step_line(false),
                    _ => return false,
                }
            }
        }
        true
    }

    /// Without a chosen note, it is for the last one of the task that has no issue.
    pub(crate) fn offer_issue_from_chosen_note(&mut self) {
        let run = self.details.as_ref().and_then(Details::chosen_note);
        self.offer_issue(run);
    }

    /// Opens its details if some are open.
    pub(crate) fn next_waiting(&mut self, forward: bool) {
        if self.details.is_none() {
            return self.next_that_needs_you(forward);
        }
        let has_some = !self.board().column(Group::NeedsYou).is_empty();
        if has_some {
            // The next one is on the board, not among the closed ones.
            self.closed = None;
            // From the task on the screen, also if it is not on the board anymore.
            if let Some(details) = &self.details {
                let space = self.spaces.shown().number;
                self.spaces.select(Card {
                    space,
                    task: details.task,
                });
            }
        }
        self.next_that_needs_you(forward);
        // Without one, the open details stay: they can be of another task than the selected.
        if has_some || self.details.is_none() {
            self.open_details();
        }
    }

    /// Looks in the details or among the tasks.
    pub(crate) fn find_next(&mut self, forward: bool) {
        if self.details.is_some() {
            self.find_in_text(None, forward);
        } else if let Some(text) = self.search.clone() {
            self.find(&text, forward);
        }
    }

    /// Without `text`, it is what was looked for last. Says so if it is not there.
    fn find_in_text(&mut self, text: Option<&str>, forward: bool) {
        let Some(details) = &mut self.details else {
            return;
        };
        let found = match text {
            Some(text) => details.find(text),
            None => details.find_again(forward),
        };
        if !found {
            self.bottom = Bottom::Wrong(say!("This text does not have it.").to_owned());
        }
    }

    fn field_key(&mut self, key: KeyEvent) {
        let (Bottom::Find(field) | Bottom::Command(field)) = &mut self.bottom else {
            return;
        };
        match field.key(key) {
            Typed::Editing => {}
            Typed::Close => self.bottom = Bottom::Keys,
            Typed::Send => {
                let text = field.text().trim().to_owned();
                let finds = matches!(self.bottom, Bottom::Find(_));
                self.bottom = Bottom::Keys;
                if text.is_empty() {
                    return;
                }
                if finds && self.details.is_some() {
                    self.find_in_text(Some(&text), true);
                } else if finds {
                    self.find(&text, true);
                    self.search = Some(text);
                } else {
                    self.run_command(&text);
                }
            }
        }
    }

    /// Full-width letters, which an input method for Japanese or Chinese types, are the same
    /// command. What follows the first word is the text for the dialog.
    fn run_command(&mut self, text: &str) {
        let (name, rest) = text.split_once(char::is_whitespace).unwrap_or((text, ""));
        let (name, rest): (String, _) = (name.nfkc().collect(), rest.trim());
        let action = Action::ALL.into_iter().find(|it| it.name() == name);
        let is_for_task = action.is_some() || matches!(&*name, "talk" | "issue");
        if is_for_task && self.command_for != self.current_card() {
            self.bottom = Bottom::Wrong(say!(
                "Another task was chosen meanwhile. Nothing happened. Type :{name} again.",
                name
            ));
            return;
        }
        match (name.as_str(), action) {
            ("q" | "quit", _) if rest.is_empty() => self.leave = true,
            ("talk", _) if rest.is_empty() => self.talk_to_current(),
            ("issue", _) if rest.is_empty() => self.offer_issue_from_chosen_note(),
            ("closed", _) if rest.is_empty() => self.open_closed(),
            ("help", _) if rest.is_empty() => self.open_help(),
            ("new", _) => self.open_form(Purpose::New, "", rest),
            (_, Some(action @ (Action::Reject | Action::Close))) if !rest.is_empty() => {
                self.act_at_once(action, rest);
            }
            (
                _,
                Some(
                    action @ (Action::Approve
                    | Action::Reject
                    | Action::Resume
                    | Action::Retry
                    | Action::Prompt
                    | Action::Drop),
                ),
            ) => {
                self.act(action, rest);
            }
            (_, Some(action)) if rest.is_empty() => self.act(action, ""),
            (_, Some(_)) => {
                self.bottom = Bottom::Wrong(say!(
                    "{name} is for the chosen task and takes no text.",
                    name
                ));
            }
            _ => self.bottom = Bottom::Wrong(say!("Not a command: {text}", text)),
        }
    }

    /// Pasted text goes into an open field and does nothing otherwise, except that no key follows
    /// a first one anymore.
    fn paste(&mut self, pasted: &str) {
        if self.top() == Top::Waits {
            self.bottom = Bottom::Keys;
        }
        if self.shows_usage.is_some() {
            self.paste_into_question(pasted);
        } else if self.settings_window.open.is_some() {
            self.paste_into_settings(pasted);
        } else if self.form.is_some() {
            self.paste_into_form(pasted);
        } else if self.project_form.is_some() {
            self.paste_into_project_form(pasted);
        } else if let Bottom::Find(field) | Bottom::Command(field) = &mut self.bottom {
            field.insert(pasted);
        }
    }

    fn mouse(&mut self, mouse: MouseEvent) {
        let position = Position::new(mouse.column, mouse.row);
        self.pointer = Some(position);
        if self.select_with(mouse) {
            return;
        }
        let is_click = mouse.kind == MouseEventKind::Down(MouseButton::Left);
        let steps = match mouse.kind {
            MouseEventKind::ScrollUp => -1,
            MouseEventKind::ScrollDown => 1,
            _ => 0,
        };
        let place = self.hits.at(position, steps != 0).cloned();
        let ends_the_wait = is_click && self.top() == Top::Waits;
        match place {
            Some((area, Does::Text(Place::Agent))) if !ends_the_wait => {
                self.terminal_mouse(mouse, area);
            }
            _ if is_click => self.click(place),
            Some((_, does)) if steps != 0 => self.wheel(&does, steps),
            _ => {}
        }
        if is_click {
            self.begin_to_select(position);
        }
    }

    fn click(&mut self, place: Option<(Rect, Does)>) {
        let (area, does) = place.unwrap_or((Rect::ZERO, Does::Nothing));
        self.digits = None;
        self.look_at_the_board();
        if self.click_after(&does) {
            return;
        }
        if self.top() == Top::Projects
            && matches!(
                does,
                Does::Nothing | Does::Column(_) | Does::List | Does::Task(_)
            )
        {
            // A click beside the list of projects goes back to the board. Where the list is
            // over the board, that is all.
            self.give_the_board_the_keys();
            if !self.is_docked() {
                return;
            }
        }
        match does {
            Does::Close => self.close_window(),
            Does::Key(key) => self.key(key),
            // These two are also in view where their keys do nothing, such as with the details.
            Does::Action(KeyAction::Usage) => {
                self.bottom = Bottom::Keys;
                self.open_usage();
            }
            Does::Action(KeyAction::UpdateNook) => {
                self.bottom = Bottom::Keys;
                self.open_new_version();
            }
            Does::Action(action) => self.press(Press::Do(action)),
            Does::OpenProjects => self.give_the_list_the_keys(),
            Does::Show(entry) => {
                self.show_entry(&entry);
                self.give_the_board_the_keys();
            }
            Does::Fold(group) => self.switch_fold(&group),
            Does::AddProject => {
                let machine = self.spaces.shown().project.machine;
                self.open_project_form(Change::Add(machine));
            }
            Does::Task(card) if self.chosen_card() == Some(card) => self.open_details(),
            Does::Task(card) if self.closed.is_some() => self.select_closed(card),
            Does::Task(card) => self.choose(card),
            Does::Item(at) => {
                if let Some(details) = &mut self.details {
                    details.pane = Pane::List;
                    details.choose(at);
                }
                self.follow_item();
            }
            Does::Line(line) => {
                if let Some(details) = &mut self.details {
                    details.lead_to(line);
                }
            }
            Does::NextReason => {
                self.show_next_reason();
            }
            Does::Pane(pane) => self.choose_pane(pane),
            Does::Text(place @ (Place::Note | Place::Text)) => {
                let row = self.pointer.map_or(0, |at| at.y.saturating_sub(area.y));
                self.choose_pane(Pane::Text);
                let pager = self.details.as_mut().and_then(Details::choosing);
                if let Some(pager) = pager.filter(|_| place == Place::Text) {
                    pager.choose_row(row.into());
                }
            }
            Does::Changes | Does::Text(Place::Changes) => self.choose_changes(),
            Does::Page => self.open_page_of_window(),
            Does::Topic(topic) => self.help = Some(topic),
            Does::Entry(key) => self.choose_entry(key),
            Does::Leave => self.leave_dialog(),
            Does::GroupRow(has_keys) => self.choose_group_row(has_keys),
            Does::Pick(at) if self.top() == Top::ProjectForm => self.pick_project(at),
            Does::Pick(at) if self.top() == Top::NewProject => self.pick_kind(at),
            Does::Pick(at) if self.top() == Top::Agree => self.open_waiting_issue(at),
            Does::Pick(at) if self.top() == Top::Usage => self.pick_account(at),
            Does::Pick(at) if self.top() == Top::Settings => self.pick_setting(at),
            Does::Part(part) => self.show_settings_part(part),
            does @ (Does::Row(_)
            | Does::InProject(_)
            | Does::Agent(_)
            | Does::Method(_)
            | Does::Priority(_)
            | Does::After(_)
            | Does::Tab(_)
            | Does::Pick(_)) => self.click_in_form(does),
            Does::Nothing
            | Does::Projects
            | Does::Column(_)
            | Does::List
            | Does::Text(Place::Agent | Place::SignIn) => {}
        }
    }

    fn close_window(&mut self) {
        match self.top() {
            Top::Help(_) => self.help = None,
            Top::Usage => self.leave_usage(),
            Top::NewVersion => self.new_version.dialog.close(),
            Top::Settings => self.settings_window.open = None,
            Top::Agree => self.agree = None,
            Top::Menu => self.menu = None,
            Top::Form => self.close_form(),
            Top::ProjectForm => self.project_form = None,
            Top::NewProject => self.new_project_key(KeyCode::Esc.into()),
            Top::Lead => self.leave_lead(),
            _ if self.talk.is_some() => self.leave_talk(),
            _ if self.details.is_some() => self.details = None,
            _ => self.closed = None,
        }
    }

    fn open_page_of_window(&mut self) {
        match self.top() {
            Top::Help(topic) => self.read_more(topic),
            Top::NewVersion => self.open_page_of_new_version(),
            Top::Agree => self.open_page_of_agreement(),
            _ => {}
        }
    }

    fn choose_pane(&mut self, pane: Pane) {
        if let Some(details) = &mut self.details {
            details.pane = pane;
        }
    }

    fn wheel(&mut self, does: &Does, steps: isize) {
        let rows = steps * WHEEL_ROWS;
        match self.top() {
            Top::Help(topic) => return self.help = Some(topic.step(steps)),
            Top::NewVersion => return self.scroll_new_version(steps),
            Top::Settings => return self.scroll_settings(steps),
            Top::Agree => return self.scroll_agreement(steps),
            // The row stays while a question is about it or a sign-in covers it.
            Top::Usage if self.account_dialog.question.is_some() || self.sign_in.is_some() => {
                return;
            }
            Top::Usage => return self.step_account(steps),
            Top::Form => return self.scroll_form(steps),
            Top::ProjectForm => return self.scroll_project_form(steps),
            Top::NewProject => return self.scroll_new_project(steps),
            _ => {}
        }
        match does {
            Does::Projects => {
                self.give_the_list_the_keys();
                self.show_nearby(steps);
            }
            Does::List => self.step(steps),
            Does::Column(group) => self.wheel_over_column(*group, steps),
            // Also beside the list of the closed tasks.
            Does::Nothing | Does::Close if self.top() == Top::Closed => self.step_closed(steps),
            Does::Pane(Pane::List) if self.reviews() => {
                let to = if steps > 0 {
                    KeyAction::Down
                } else {
                    KeyAction::Up
                };
                self.choose_pane(Pane::List);
                self.review_does(to);
            }
            Does::Pane(Pane::List) => {
                if let Some(details) = &mut self.details {
                    details.step(steps);
                }
            }
            Does::Pane(Pane::Text) | Does::Text(Place::Note | Place::Text) => {
                if let Some(pager) = self.details.as_mut().and_then(Details::pager) {
                    pager.scroll(rows);
                }
            }
            Does::Changes | Does::Text(Place::Changes) => self.scroll_changes(rows),
            _ => {}
        }
    }

    /// Moves in the column if the selected task is there, and else selects its first task.
    fn wheel_over_column(&mut self, group: Group, steps: isize) {
        let board = self.board();
        let selected = { self.spaces.selected() }.and_then(|card| board.position(card));
        if selected.is_some_and(|(selected, _)| selected == group) {
            self.step(steps);
        } else if let Some(&first) = board.column(group).first() {
            self.choose(first);
        }
    }
}

/// A full-width character becomes the one of the keyboard that it is a form of.
fn half_width(code: KeyCode) -> KeyCode {
    let KeyCode::Char(char) = code else {
        return code;
    };
    KeyCode::Char(match char {
        '\u{3000}' => ' ',
        '！'..='～' => {
            // The block has the characters of ASCII in the same order.
            let offset = u32::from(char) - u32::from('！');
            char::from_u32(u32::from('!') + offset).unwrap_or(char)
        }
        _ => char,
    })
}

#[cfg(test)]
mod tests;
