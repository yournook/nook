//! What the keys, the mouse and pasted text do.

use ratatui::crossterm::event::{
    Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use ratatui::layout::{Position, Rect};
use unicode_normalization::UnicodeNormalization;

use crate::action::Action;
use crate::app::{App, Bottom, Group, LeaveKey};
use crate::details::{Details, Pane};
use crate::field::{Field, Typed};
use crate::form::Purpose;
use crate::help::Topic;
use crate::project_form::Change;
use crate::project_group::{Card, Digits};
use crate::select::Place;
use crate::ui::Does;

/// What is said when `esc` is pressed on the board.
const ESCAPE_HINT: &str = "Press q twice to leave nook. The tasks keep running.";

/// How far the wheel moves a text.
pub(crate) const WHEEL_ROWS: isize = 3;

/// How many cards `ctrl+d` and `ctrl+u` move.
const CARDS: isize = 3;

/// What is said when a key of the board is a letter of another script.
pub(crate) const LETTER_HINT: &str = "The keys are English letters. Switch the input to English.";

/// What can get the keys. What comes first is above what comes after it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Top {
    Help(Topic),
    Usage,
    Number,
    /// The issues that wait for a person.
    Agree,
    Form,
    /// The tasks behind a dropped or cleaned one.
    Behind,
    ProjectForm,
    NewProject,
    Menu,
    /// The list of projects, while it has the keys.
    Projects,
    /// The field in the last row.
    Field,
    Talk,
    Details,
    Closed,
    Board,
}

impl App {
    /// Does what an event of the terminal asks for.
    pub(crate) fn event(&mut self, event: Event) {
        match event {
            Event::FocusGained => self.notifier.has_focus = Some(true),
            Event::FocusLost => self.notifier.has_focus = Some(false),
            _ => {}
        }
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

    /// What gets the keys, because it is above everything else that is open.
    pub(crate) fn top(&self) -> Top {
        if let Some(topic) = self.help {
            return Top::Help(topic);
        }
        match self.bottom {
            _ if self.shows_usage => Top::Usage,
            _ if self.number.is_some() => Top::Number,
            _ if self.agree.is_some() => Top::Agree,
            _ if self.form.is_some() => Top::Form,
            _ if self.behind.is_some() => Top::Behind,
            _ if self.project_form.is_some() => Top::ProjectForm,
            _ if self.new_project.is_some() => Top::NewProject,
            _ if self.menu.is_some() => Top::Menu,
            _ if self.list_has_keys() => Top::Projects,
            Bottom::Find(_) | Bottom::Command(_) => Top::Field,
            _ if self.talk.is_some() => Top::Talk,
            _ if self.details.is_some() => Top::Details,
            _ if self.closed.is_some() => Top::Closed,
            _ => Top::Board,
        }
    }

    /// Does what `key` does on the screen that is shown.
    pub(crate) fn key(&mut self, mut key: KeyEvent) {
        let digits = self.take_digits();
        let has_field = self.has_dialog()
            || self.account_dialog.question.is_some()
            || matches!(self.bottom, Bottom::Find(_) | Bottom::Command(_));
        let types = has_field
            && self.number.is_none()
            && self.new_project.is_none()
            && self.behind.as_ref().is_none_or(|open| open.has_field());
        if !types {
            key.code = half_width(key.code);
        }
        let modified = !key.modifiers.difference(KeyModifiers::SHIFT).is_empty();
        let pressed = match key.code {
            KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                Some(LeaveKey::CtrlC)
            }
            KeyCode::Char('q') if !modified => Some(LeaveKey::Q),
            _ => None,
        };
        if let Bottom::Leave(asked) = self.bottom {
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
        if top != Top::Field {
            self.bottom = Bottom::Keys;
        }
        // With exact keys, `ctrl+c` on a Russian keyboard is a letter of its script too.
        let other_script = matches!(key.code, KeyCode::Char(char) if !char.is_ascii());
        let modified = modified && !other_script;
        let control = key.modifiers == KeyModifiers::CONTROL;
        match top {
            Top::Help(topic) => self.help_key(topic, key),
            Top::Usage => self.usage_key(key),
            Top::Number => self.number_key(key),
            Top::Agree => self.agree_key(key),
            Top::Form => self.form_key(key),
            Top::Behind => self.behind_key(key),
            Top::ProjectForm => self.project_form_key(key),
            Top::NewProject => self.new_project_key(key),
            Top::Projects | Top::Board
                if modified && control && self.go_to_a_neighbor(key.code) => {}
            Top::Projects => self.projects_key(key, digits),
            Top::Field => self.field_key(key),
            Top::Talk if modified && control => self.talk_control(key.code),
            Top::Details | Top::Closed | Top::Board if modified && control => {
                self.half_page(key.code);
            }
            _ if modified => {}
            Top::Talk => self.talk_key(key.code),
            Top::Details => self.details_key(key),
            Top::Closed => self.closed_key(key),
            Top::Menu | Top::Board => self.board_key(key, digits),
        }
    }

    /// `typed` are the digits that came just before.
    fn board_key(&mut self, key: KeyEvent, typed: Option<Digits>) {
        let shift = key.modifiers.contains(KeyModifiers::SHIFT);
        match key.code {
            KeyCode::Char('q') => self.bottom = Bottom::Leave(LeaveKey::Q),
            KeyCode::Esc if self.search.is_some() => self.search = None,
            KeyCode::Esc => self.bottom = Bottom::Message(ESCAPE_HINT.to_owned()),
            KeyCode::Char('j') | KeyCode::Down => self.step(1),
            KeyCode::Char('k') | KeyCode::Up => self.step(-1),
            KeyCode::Char('h') | KeyCode::Left => {
                if !self.sideways(false) {
                    self.give_the_list_the_keys();
                }
            }
            KeyCode::Char('l') | KeyCode::Right => {
                self.sideways(true);
            }
            // The second `g` of `g g` changes nothing.
            KeyCode::Char('g') | KeyCode::Home => self.step(isize::MIN),
            KeyCode::Char('G') | KeyCode::End => self.step(isize::MAX),
            KeyCode::Tab if shift => self.next_that_needs_you(false),
            KeyCode::Tab => self.next_that_needs_you(true),
            KeyCode::BackTab => self.next_that_needs_you(false),
            KeyCode::Enter => self.open_details(),
            KeyCode::Char('v') => self.open_closed(),
            KeyCode::Char('u') => self.open_usage(),
            KeyCode::Char('A') => self.open_waiting_issues(),
            KeyCode::Char('S') => self.read_issues_now(),
            KeyCode::Char('w') => self.give_the_list_the_keys(),
            KeyCode::Char('b') => self.switch_the_list(),
            KeyCode::Char(digit @ '0'..='9') => self.number_on_the_board(typed, digit),
            KeyCode::Char('n') if self.search.is_some() => self.find_again(true),
            KeyCode::Char('N') => self.find_again(false),
            code => self.common_key(code),
        }
    }

    /// The keys that do the same on the board, in the details, and in a conversation.
    pub(crate) fn common_key(&mut self, code: KeyCode) {
        let KeyCode::Char(char) = code else {
            return;
        };
        match char {
            ' ' => self.menu = Some(0),
            '?' => self.open_help(),
            '/' => self.bottom = Bottom::Find(Field::line()),
            ':' => {
                self.bottom = Bottom::Command(Field::line());
                self.command_for = self.current_card();
            }
            'n' => self.open_form(Purpose::New, "", ""),
            'i' => self.talk_to_current(),
            'o' => self.show_asked(),
            'O' => self.open_page(),
            'P' => self.show_current_number(),
            'I' => self.offer_issue_from_chosen_note(),
            'B' => self.show_behind(),
            _ if !char.is_ascii() => self.bottom = Bottom::Wrong(LETTER_HINT.to_owned()),
            _ => {
                let live = &self.spaces.shown().live;
                let overview = self.current().and_then(|id| live.task(id));
                if let Some(action) = Action::of_key(char, overview) {
                    self.act(action, "");
                }
            }
        }
    }

    /// `ctrl+d` and `ctrl+u` move the text of the details, whichever part has the
    /// keys, on the board by some cards, and in the list of the closed tasks by half of
    /// its height.
    fn half_page(&mut self, code: KeyCode) {
        let down = match code {
            KeyCode::Char('d') => true,
            KeyCode::Char('u') => false,
            _ => return,
        };
        if self.details.is_none() && self.closed.is_some() {
            self.half_page_closed(down);
        } else if self.details.is_none() {
            self.step(if down { CARDS } else { -CARDS });
        } else if let Some(pager) = self.details.as_mut().and_then(Details::pager) {
            pager.half_page(down);
        }
    }

    fn details_key(&mut self, key: KeyEvent) {
        if key.code == KeyCode::Enter && self.follow_item() {
            return;
        }
        let Some(details) = &mut self.details else {
            return;
        };
        match key.code {
            KeyCode::Esc if details.search.is_some() => details.search = None,
            KeyCode::Char('q') | KeyCode::Esc => {
                if details.pane == Pane::Text {
                    details.pane = Pane::List;
                } else {
                    self.leave_details();
                }
            }
            KeyCode::Char('j') | KeyCode::Down => details.move_by(1),
            KeyCode::Char('k') | KeyCode::Up => details.move_by(-1),
            // The second `g` of `g g` changes nothing.
            KeyCode::Char('g') | KeyCode::Home => details.move_to_end(false),
            KeyCode::Char('G') | KeyCode::End => details.move_to_end(true),
            KeyCode::Char('l') | KeyCode::Right | KeyCode::Enter => details.pane = Pane::Text,
            KeyCode::Char('h') | KeyCode::Left => details.pane = Pane::List,
            KeyCode::Char('e') => details.switch_stream(),
            KeyCode::Tab if key.modifiers.contains(KeyModifiers::SHIFT) => self.next_details(false),
            KeyCode::Tab => self.next_details(true),
            KeyCode::BackTab => self.next_details(false),
            KeyCode::Char('n') if details.search.is_some() => self.find_in_text(None, true),
            KeyCode::Char('N') => self.find_in_text(None, false),
            code => self.common_key(code),
        }
    }

    /// Offers an issue from the note that is chosen in the details, or else from the
    /// last note of the task without one.
    fn offer_issue_from_chosen_note(&mut self) {
        let run = self.details.as_ref().and_then(Details::chosen_note);
        self.offer_issue(run);
    }

    /// Opens the details of the next task that needs the user.
    fn next_details(&mut self, forward: bool) {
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

    pub(crate) fn find_again(&mut self, forward: bool) {
        if let Some(text) = self.search.clone() {
            self.find(&text, forward);
        }
    }

    /// Finds `text` in the text of the details, or finds again what was looked for
    /// last. Says so if it is not there.
    fn find_in_text(&mut self, text: Option<&str>, forward: bool) {
        let Some(details) = &mut self.details else {
            return;
        };
        let found = match text {
            Some(text) => details.find(text),
            None => details.find_again(forward),
        };
        if !found {
            self.bottom = Bottom::Wrong("This text does not have it.".to_owned());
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

    /// Full-width letters, which an input method for Japanese or Chinese
    /// types, are the same command. What follows the first word is the text for
    /// the dialog, as it was typed.
    fn run_command(&mut self, text: &str) {
        let (name, rest) = text.split_once(char::is_whitespace).unwrap_or((text, ""));
        let (name, rest): (String, _) = (name.nfkc().collect(), rest.trim());
        let action = Action::ALL.into_iter().find(|it| it.name() == name);
        let is_for_task = action.is_some() || matches!(&*name, "talk" | "issue" | "behind");
        if is_for_task && self.command_for != self.current_card() {
            self.bottom = Bottom::Wrong(format!(
                "Another task was chosen meanwhile. Nothing happened. Type :{name} again."
            ));
            return;
        }
        match (name.as_str(), action) {
            ("q" | "quit", _) if rest.is_empty() => self.leave = true,
            ("talk", _) if rest.is_empty() => self.talk_to_current(),
            ("issue", _) if rest.is_empty() => self.offer_issue_from_chosen_note(),
            ("behind", _) if rest.is_empty() => self.show_behind(),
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
                self.bottom =
                    Bottom::Wrong(format!("{name} is for the chosen task and takes no text."));
            }
            _ => self.bottom = Bottom::Wrong(format!("Not a command: {text}")),
        }
    }

    /// Pasted text goes into an open field and does nothing otherwise.
    fn paste(&mut self, pasted: &str) {
        if self.number.is_some() {
            // The field of the dialog behind it cannot be seen.
            return;
        }
        if self.shows_usage {
            self.paste_into_question(pasted);
        } else if self.form.is_some() {
            self.paste_into_form(pasted);
        } else if self.behind.is_some() {
            self.paste_behind(pasted);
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
        match place {
            Some((area, Does::Text(Place::Agent))) => self.terminal_mouse(mouse, area),
            _ if is_click => self.click(place),
            Some((_, does)) if steps != 0 => self.wheel(&does, steps),
            _ => {}
        }
        if is_click {
            self.begin_to_select(position);
        }
    }

    /// Does what a click on `place` does.
    fn click(&mut self, place: Option<(Rect, Does)>) {
        let on = place.as_ref().and_then(|(area, _)| self.card_under(*area));
        let does = place.map_or(Does::Nothing, |(_, does)| does);
        self.digits = None;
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
            Does::Number(number) => {
                if let Some(card) = on {
                    self.turn_to(card.space);
                }
                self.show_number(number);
            }
            Does::OpenProjects => self.give_the_list_the_keys(),
            Does::Show(entry) => {
                self.show_entry(&entry);
                self.give_the_board_the_keys();
            }
            Does::Fold(group) => self.switch_fold(&group),
            Does::AddProject => self.open_project_form(Change::Add),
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
            Does::Pane(pane) => self.choose_pane(pane),
            Does::Text(Place::Note | Place::Text) => self.choose_pane(Pane::Text),
            Does::Changes | Does::Text(Place::Changes) => self.choose_changes(),
            Does::Page => self.open_page_of_window(),
            Does::Topic(topic) => self.help = Some(topic),
            Does::Entry(at) => self.choose_entry(at),
            Does::Leave => self.leave_dialog(),
            Does::GroupRow(has_keys) => self.choose_group_row(has_keys),
            Does::Pick(at) if self.top() == Top::ProjectForm => self.pick_project(at),
            Does::Pick(at) if self.top() == Top::NewProject => self.pick_kind(at),
            Does::Pick(at) if self.top() == Top::Agree => self.open_waiting_issue(at),
            Does::After(task) if self.top() == Top::Behind => self.mark_behind(task),
            Does::Pick(at) if self.top() == Top::Usage => self.pick_account(at),
            does @ (Does::Row(_)
            | Does::InProject(_)
            | Does::Agent(_)
            | Does::Method(_)
            | Does::Priority(_)
            | Does::After(_)
            | Does::Mark(_)
            | Does::Planned(_)
            | Does::Tab(_)
            | Does::Pick(_)) => self.click_in_form(does),
            Does::Nothing
            | Does::Projects
            | Does::Column(_)
            | Does::List
            | Does::Text(Place::Agent | Place::SignIn) => {}
        }
    }

    /// The card that the number in `area` is on, if it is on one.
    fn card_under(&self, area: Rect) -> Option<Card> {
        let from_above = self.hits.places.iter().rev();
        let mut there = from_above.filter(|(it, _)| it.contains(area.as_position()));
        let below = there.find(|(_, does)| !matches!(does, Does::Number(_)));
        match below {
            Some((_, Does::Task(card))) => Some(*card),
            _ => None,
        }
    }

    /// Closes what is open over the board, or only what is on top of that.
    fn close_window(&mut self) {
        match self.top() {
            Top::Help(_) => self.help = None,
            Top::Usage => self.leave_usage(),
            Top::Number => self.number = None,
            Top::Agree => self.agree = None,
            Top::Menu => self.menu = None,
            Top::Form => self.close_form(),
            Top::Behind => self.behind = None,
            Top::ProjectForm => self.project_form = None,
            Top::NewProject => self.new_project_key(KeyCode::Esc.into()),
            _ if self.talk.is_some() => self.leave_talk(),
            _ if self.details.is_some() => self.details = None,
            _ => self.closed = None,
        }
    }

    /// Opens the page that the window on top is about.
    fn open_page_of_window(&mut self) {
        match self.top() {
            Top::Help(topic) => self.read_more(topic),
            Top::Number => self.open_page_of_number(),
            Top::Agree => self.open_page_of_agreement(),
            _ => {}
        }
    }

    fn choose_pane(&mut self, pane: Pane) {
        if let Some(details) = &mut self.details {
            details.pane = pane;
        }
    }

    /// Moves what is at a place by `steps` of the wheel.
    fn wheel(&mut self, does: &Does, steps: isize) {
        let rows = steps * WHEEL_ROWS;
        match self.top() {
            Top::Help(topic) => return self.help = Some(topic.step(steps)),
            Top::Number => return self.scroll_number(rows),
            Top::Agree => return self.scroll_agreement(steps),
            // The row stays while a question is about it or a sign-in covers it.
            Top::Usage if self.account_dialog.question.is_some() || self.sign_in.is_some() => {
                return;
            }
            Top::Usage => return self.step_account(steps),
            Top::Form => return self.scroll_form(steps),
            Top::Behind => return self.scroll_behind(steps),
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

    /// The wheel over a column moves in it if the selected task is there, and else
    /// selects its first task.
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

/// `code`, with a full-width character as the one of the keyboard that it is a
/// form of.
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
mod tests {
    use nook_core::task::{Task, TaskState};
    use ratatui::crossterm::event::{
        Event, KeyCode, KeyEvent, KeyEventKind, KeyEventState, KeyModifiers, MouseButton,
        MouseEventKind,
    };

    use crate::app::{App, Bottom};
    use crate::fixtures::*;
    use crate::reader::Source;
    use crate::theme::Scheme;
    use crate::ui::Does;
    use nook_core::config::OnFail;

    fn key(app: &mut App, code: KeyCode, modifiers: KeyModifiers, kind: KeyEventKind) {
        app.event(Event::Key(KeyEvent {
            code,
            modifiers,
            kind,
            state: KeyEventState::NONE,
        }));
    }

    fn ctrl_c(app: &mut App) {
        key(
            app,
            KeyCode::Char('c'),
            KeyModifiers::CONTROL,
            KeyEventKind::Press,
        );
    }

    /// What is in the open field.
    fn typed(app: &App) -> &str {
        match &app.bottom {
            Bottom::Find(field) | Bottom::Command(field) => field.text(),
            other => panic!("no field is open: {other:?}"),
        }
    }

    /// Two tasks that need the user, one working, one queued, one ready.
    fn board() -> Vec<Task> {
        vec![
            task(1, TaskState::Queued, "waits for a slot", 40),
            verifying(2, (1, 2, "lint"), 70),
            task(3, TaskState::Passed, "all checks passed", 300),
            task(4, TaskState::Failed, "test: exit code 101", 600),
            task(5, TaskState::Error, "agent: exit code 1", 900),
            task(6, TaskState::Running, "started", 20),
        ]
    }

    fn drawn(width: u16, height: u16) -> App {
        let mut app = app(Scheme::Dark, board());
        render(&mut app, width, height);
        app
    }

    #[test]
    fn q_asks_and_q_again_leaves() {
        let mut app = drawn(132, 40);

        press(&mut app, KeyCode::Char('q'));
        assert!(!app.leave);
        assert_eq!(app.bottom, Bottom::Leave(crate::app::LeaveKey::Q));

        press(&mut app, KeyCode::Char('q'));
        assert!(app.leave);
    }

    #[test]
    fn another_key_takes_the_question_back_and_does_what_it_usually_does() {
        let mut app = drawn(132, 40);
        let before = app.spaces.shown().selected;

        press(&mut app, KeyCode::Char('q'));
        press(&mut app, KeyCode::Char('j'));

        assert!(!app.leave);
        assert_eq!(app.bottom, Bottom::Keys);
        assert_ne!(
            app.spaces.shown().selected,
            before,
            "the j moved the selection"
        );
        press(&mut app, KeyCode::Char('q'));
        assert!(!app.leave, "the question starts again");
    }

    #[test]
    fn ctrl_c_asks_and_ctrl_c_again_leaves() {
        let mut app = drawn(132, 40);

        ctrl_c(&mut app);
        assert!(!app.leave);
        press(&mut app, KeyCode::Char('x'));
        assert!(!app.leave);
        assert_eq!(app.bottom, Bottom::Keys);

        ctrl_c(&mut app);
        ctrl_c(&mut app);
        assert!(app.leave);
    }

    #[test]
    fn the_other_key_does_not_answer_the_question() {
        let mut app = drawn(132, 40);

        press(&mut app, KeyCode::Char('q'));
        ctrl_c(&mut app);
        assert!(!app.leave, "ctrl+c does not answer the question of q");

        press(&mut app, KeyCode::Char('q'));
        assert!(!app.leave, "q does not answer the question of ctrl+c");
        press(&mut app, KeyCode::Char('q'));
        assert!(app.leave);
    }

    #[test]
    fn ctrl_c_also_asks_while_a_field_is_open_and_q_is_a_letter_in_it() {
        let mut app = drawn(132, 40);

        type_keys(&mut app, "/qq");
        assert!(!app.leave);
        assert_eq!(typed(&app), "qq");

        ctrl_c(&mut app);
        assert!(!app.leave);
        ctrl_c(&mut app);
        assert!(app.leave);
    }

    #[test]
    fn a_colon_command_can_leave_at_once() {
        for command in [":q", ":quit"] {
            let mut app = drawn(132, 40);
            type_keys(&mut app, command);
            press(&mut app, KeyCode::Enter);
            assert!(app.leave, "{command}");
        }
    }

    #[test]
    fn another_command_says_that_it_is_not_one() {
        let mut app = drawn(132, 40);

        type_keys(&mut app, ":ship it");
        press(&mut app, KeyCode::Enter);

        assert!(!app.leave);
        assert_eq!(
            app.bottom,
            Bottom::Wrong("Not a command: ship it".to_owned())
        );
    }

    #[test]
    fn esc_on_the_board_does_not_leave_and_says_to_press_q_twice() {
        let mut app = drawn(132, 40);

        press(&mut app, KeyCode::Esc);
        press(&mut app, KeyCode::Esc);

        assert!(!app.leave);
        let Bottom::Message(message) = &app.bottom else {
            panic!("{:?}", app.bottom)
        };
        assert!(message.contains("q twice"), "{message}");
    }

    #[test]
    fn a_key_that_is_released_does_not_count() {
        let mut app = drawn(132, 40);

        for _ in 0..2 {
            key(
                &mut app,
                KeyCode::Char('q'),
                KeyModifiers::NONE,
                KeyEventKind::Release,
            );
        }
        assert_eq!(app.bottom, Bottom::Keys);

        key(
            &mut app,
            KeyCode::Char('q'),
            KeyModifiers::NONE,
            KeyEventKind::Repeat,
        );
        assert_ne!(app.bottom, Bottom::Keys, "a repeat counts");
    }

    #[test]
    fn pasted_text_goes_into_an_open_field_without_control_characters() {
        let mut app = drawn(132, 40);

        press(&mut app, KeyCode::Char('/'));
        app.event(Event::Paste("fo\u{1b}[2Jo\nbar\u{7}".to_owned()));

        assert_eq!(typed(&app), "foo bar");
    }

    #[test]
    fn pasted_text_does_nothing_outside_a_field_so_a_pasted_qq_does_not_leave() {
        let mut app = drawn(132, 40);

        app.event(Event::Paste("qq".to_owned()));
        app.event(Event::Paste("q".to_owned()));

        assert!(!app.leave);
        assert_eq!(app.bottom, Bottom::Keys);
    }

    #[test]
    fn the_first_task_that_needs_the_user_is_chosen_at_the_start() {
        let app = drawn(132, 40);

        // Failed before Error.
        assert_eq!(app.spaces.shown().selected, Some(id(4)));
    }

    #[test]
    fn without_a_task_that_needs_the_user_the_first_card_is_chosen() {
        let mut app = app(
            Scheme::Dark,
            vec![
                task(1, TaskState::Queued, "waits", 5),
                task(2, TaskState::Passed, "ok", 5),
                task(3, TaskState::Running, "started", 5),
            ],
        );
        render(&mut app, 132, 40);

        assert_eq!(
            app.spaces.shown().selected,
            Some(id(3)),
            "the first of the list: working"
        );
    }

    #[test]
    fn h_and_l_go_to_the_next_column_that_is_not_empty_at_the_same_place_or_the_last() {
        let mut app = drawn(132, 40);
        assert_eq!(app.spaces.shown().selected, Some(id(4)));

        press(&mut app, KeyCode::Char('j'));
        assert_eq!(
            app.spaces.shown().selected,
            Some(id(5)),
            "down in Needs you"
        );
        press(&mut app, KeyCode::Char('l'));
        assert_eq!(
            app.spaces.shown().selected,
            Some(id(3)),
            "the only card of Ready"
        );
        press(&mut app, KeyCode::Char('l'));
        assert_eq!(
            app.spaces.shown().selected,
            Some(id(3)),
            "no column to the right"
        );
        press(&mut app, KeyCode::Char('h'));
        assert_eq!(
            app.spaces.shown().selected,
            Some(id(4)),
            "the place in Ready, the first"
        );
        press(&mut app, KeyCode::Char('h'));
        assert_eq!(
            app.spaces.shown().selected,
            Some(id(6)),
            "the first of Working"
        );
        press(&mut app, KeyCode::Char('h'));
        assert_eq!(
            app.spaces.shown().selected,
            Some(id(1)),
            "Queued is the column on the left"
        );
        press(&mut app, KeyCode::Char('k'));
        assert_eq!(app.spaces.shown().selected, Some(id(1)), "the top stops");
    }

    #[test]
    fn the_arrows_move_like_h_j_k_l() {
        let mut keys = drawn(132, 40);
        let mut arrows = drawn(132, 40);

        for (letter, arrow) in [
            ('l', KeyCode::Right),
            ('j', KeyCode::Down),
            ('h', KeyCode::Left),
            ('k', KeyCode::Up),
            ('j', KeyCode::Down),
        ] {
            press(&mut keys, KeyCode::Char(letter));
            press(&mut arrows, arrow);
            assert_eq!(keys.spaces.shown().selected, arrows.spaces.shown().selected);
        }
    }

    #[test]
    fn the_list_goes_through_the_groups_with_j_and_k_and_has_no_columns() {
        let mut app = drawn(80, 24);
        assert_eq!(app.spaces.shown().selected, Some(id(4)));

        let mut seen = vec![app.spaces.shown().selected.unwrap().get()];
        for _ in 0..5 {
            press(&mut app, KeyCode::Char('j'));
            seen.push(app.spaces.shown().selected.unwrap().get());
        }
        // Needs you, Working, Queued, Ready.
        assert_eq!(seen, [4, 5, 6, 2, 1, 3]);
        press(&mut app, KeyCode::Char('l'));
        press(&mut app, KeyCode::Char('h'));
        assert_eq!(
            app.spaces.shown().selected,
            Some(id(3)),
            "h and l do nothing in the list"
        );
    }

    #[test]
    fn tab_goes_round_the_tasks_that_need_the_user_and_shift_tab_goes_back() {
        let mut app = drawn(132, 40);
        press(&mut app, KeyCode::Char('l'));
        assert_eq!(app.spaces.shown().selected, Some(id(3)));

        press(&mut app, KeyCode::Tab);
        assert_eq!(
            app.spaces.shown().selected,
            Some(id(4)),
            "from outside, the first"
        );
        press(&mut app, KeyCode::Tab);
        assert_eq!(app.spaces.shown().selected, Some(id(5)));
        press(&mut app, KeyCode::Tab);
        assert_eq!(app.spaces.shown().selected, Some(id(4)), "round");
        press(&mut app, KeyCode::BackTab);
        assert_eq!(app.spaces.shown().selected, Some(id(5)), "back, round");
    }

    #[test]
    fn tab_says_so_when_no_task_needs_the_user() {
        let mut app = app(
            Scheme::Dark,
            vec![task(1, TaskState::Running, "started", 5)],
        );
        render(&mut app, 132, 40);

        press(&mut app, KeyCode::Tab);

        assert_eq!(app.bottom, Bottom::done("No task needs you."));
        assert_eq!(app.spaces.shown().selected, Some(id(1)));
    }

    #[test]
    fn find_looks_in_the_number_the_prompt_the_reason_and_the_branch_whatever_the_case() {
        let mut tasks = board();
        tasks[0].prompt = Some("Update the CHANGELOG".to_owned());
        tasks[2].branch = "feature/Login".to_owned();
        let mut app = app(Scheme::Dark, tasks);
        render(&mut app, 132, 40);

        for (text, found) in [
            ("changelog", 1),
            ("LOGIN", 3),
            ("exit code 1", 4),
            ("101", 4),
            ("lint", 2),
            ("6", 6),
        ] {
            type_keys(&mut app, &format!("/{text}"));
            press(&mut app, KeyCode::Enter);
            assert_eq!(app.spaces.shown().selected, Some(id(found)), "{text}");
            assert_eq!(app.bottom, Bottom::Keys, "{text}");
        }
    }

    #[test]
    fn find_takes_the_forms_of_a_word_for_the_same() {
        for (prompt, usual) in [
            ("ｶﾞｰﾄﾞを直す", "ガード"),
            ("カ\u{3099}ート\u{3099}を直す", "ガード"),
            ("Fix the LOGIN", "login"),
            ("Ouvrir le CAFE\u{301}", "café"),
        ] {
            let mut tasks = board();
            tasks[0].prompt = Some(prompt.to_owned());
            let mut app = app(Scheme::Dark, tasks);
            render(&mut app, 132, 40);

            type_keys(&mut app, &format!("/{usual}"));
            press(&mut app, KeyCode::Enter);

            assert_eq!(
                app.spaces.shown().selected,
                Some(id(1)),
                "{usual} in {prompt}"
            );
        }
    }

    #[test]
    fn full_width_letters_are_keys_and_commands() {
        let mut half = drawn(132, 40);
        let mut full = drawn(132, 40);
        for (key, wide) in [('l', 'ｌ'), ('h', 'ｈ'), ('j', 'ｊ'), ('k', 'ｋ')] {
            press(&mut half, KeyCode::Char(key));
            press(&mut full, KeyCode::Char(wide));
            assert_eq!(
                full.spaces.shown().selected,
                half.spaces.shown().selected,
                "{wide}"
            );
        }
        press(&mut full, KeyCode::Char('\u{3000}'));
        assert_eq!(full.bottom, Bottom::Keys, "the full-width space is a space");

        type_keys(&mut full, "／ｑ");
        assert_eq!(typed(&full), "ｑ", "in a field it is the letter itself");
        press(&mut full, KeyCode::Esc);

        type_keys(&mut full, "ｑｑ");
        assert!(full.leave);
        let mut command = drawn(132, 40);
        type_keys(&mut command, "：ｑｕｉｔ");
        press(&mut command, KeyCode::Enter);
        assert!(command.leave);
    }

    #[test]
    fn a_letter_of_another_script_says_that_the_keys_are_english_letters() {
        for letter in ['й', 'あ', '検', 'ㅂ', 'ๆ', 'ش'] {
            let mut app = drawn(132, 40);
            let before = app.spaces.shown().selected;

            press(&mut app, KeyCode::Char(letter));
            let after_the_letter = app.bottom.clone();
            press(&mut app, KeyCode::Char('k'));
            let control = KeyModifiers::CONTROL;
            key(
                &mut app,
                KeyCode::Char(letter),
                control,
                KeyEventKind::Press,
            );
            assert_eq!(app.bottom, after_the_letter, "also with ctrl");

            let Bottom::Wrong(message) = &app.bottom else {
                panic!("{letter}: {:?}", app.bottom)
            };
            assert!(message.contains("English letters"), "{message}");
            assert_eq!(app.spaces.shown().selected, before);
        }
    }

    #[test]
    fn pasted_line_breaks_do_not_send_a_search() {
        let mut app = drawn(132, 40);

        press(&mut app, KeyCode::Char('/'));
        app.event(Event::Paste("exit\rcode 1\r\n".to_owned()));

        assert_eq!(typed(&app), "exit code 1 ");
        press(&mut app, KeyCode::Enter);
        assert_eq!(app.spaces.shown().selected, Some(id(5)));
    }

    #[test]
    fn n_and_shift_n_go_to_the_next_and_the_previous_match_and_round() {
        let mut app = drawn(132, 40);
        type_keys(&mut app, "/exit code");
        press(&mut app, KeyCode::Enter);
        // The list order is Needs you, Working, Queued, Ready: 4, 5, ...
        assert_eq!(
            app.spaces.shown().selected,
            Some(id(5)),
            "the first after the chosen 4"
        );

        press(&mut app, KeyCode::Char('n'));
        assert_eq!(app.spaces.shown().selected, Some(id(4)), "round");
        press(&mut app, KeyCode::Char('N'));
        assert_eq!(app.spaces.shown().selected, Some(id(5)));
    }

    #[test]
    fn find_says_so_when_nothing_matches_and_esc_closes_the_field() {
        let mut app = drawn(132, 40);

        type_keys(&mut app, "/nothing like this");
        press(&mut app, KeyCode::Enter);
        assert_eq!(app.spaces.shown().selected, Some(id(4)));
        let Bottom::Wrong(message) = &app.bottom else {
            panic!("{:?}", app.bottom)
        };
        assert!(message.contains("nothing like this"), "{message}");

        type_keys(&mut app, "/abc");
        press(&mut app, KeyCode::Esc);
        assert_eq!(app.bottom, Bottom::Keys);
        assert!(!app.leave);
    }

    #[test]
    fn the_selection_follows_its_task_into_another_column() {
        let mut app = drawn(132, 40);
        assert_eq!(app.spaces.shown().selected, Some(id(4)));

        let mut moved = task(4, TaskState::Passed, "approved", 1);
        moved.previous_state = Some(TaskState::Failed);
        put(&mut app, moved);

        assert_eq!(app.spaces.shown().selected, Some(id(4)));
        assert_eq!(
            app.spaces.shown().board().position(id(4)).unwrap().0,
            crate::app::Group::Ready
        );
    }

    #[test]
    fn when_the_task_leaves_the_board_the_card_at_its_place_is_chosen() {
        let mut app = drawn(132, 40);
        press(&mut app, KeyCode::Char('j'));
        assert_eq!(
            app.spaces.shown().selected,
            Some(id(5)),
            "the second of Needs you"
        );

        put(&mut app, task(5, TaskState::Cleaned, "removed", 1));

        // Needs you has the task 4 left, which is now the last card there.
        assert_eq!(app.spaces.shown().selected, Some(id(4)));
        put(&mut app, task(4, TaskState::Cleaned, "removed", 1));
        assert_eq!(
            app.spaces.shown().selected,
            Some(id(6)),
            "the first of the next group of the list: Working"
        );
    }

    /// The middle of the card of task `number`, as the last drawing put it.
    fn middle_of(app: &App, number: u64) -> (u16, u16) {
        let card = app.hits.place(&Does::Task(card_of(app, number)));
        let area = card.unwrap_or_else(|| panic!("task {number} is not on the screen"));
        (area.x + area.width / 2, area.y + area.height / 2)
    }

    #[test]
    fn a_click_on_a_card_chooses_the_card_that_the_keys_choose() {
        for keys in ["l", "h", "j", "jl", "hh", "hhl", "lk"] {
            let mut by_keys = drawn(132, 40);
            type_keys(&mut by_keys, keys);
            let chosen = by_keys.spaces.shown().selected.unwrap();

            let mut by_mouse = drawn(132, 40);
            let at = middle_of(&by_mouse, chosen.get());
            click(&mut by_mouse, at);

            assert_eq!(by_mouse.spaces.shown().selected, Some(chosen), "{keys}");
        }
    }

    #[test]
    fn a_click_on_a_row_of_the_list_chooses_the_task_of_the_row() {
        let mut app = drawn(80, 24);

        let at = middle_of(&app, 1);
        click(&mut app, at);

        assert_eq!(app.spaces.shown().selected, Some(id(1)));
    }

    #[test]
    fn a_click_that_hits_no_card_and_a_release_change_nothing() {
        let mut app = drawn(132, 40);

        click(&mut app, (0, 39));
        mouse(&mut app, MouseEventKind::Up(MouseButton::Left), (5, 5));

        assert_eq!(app.spaces.shown().selected, Some(id(4)));
    }

    #[test]
    fn the_wheel_over_the_column_of_the_chosen_card_moves_like_j_and_k() {
        let mut by_keys = drawn(132, 40);
        let mut by_wheel = drawn(132, 40);
        let at = middle_of(&by_wheel, 4);

        press(&mut by_keys, KeyCode::Char('j'));
        mouse(&mut by_wheel, MouseEventKind::ScrollDown, at);
        assert_eq!(
            by_wheel.spaces.shown().selected,
            by_keys.spaces.shown().selected
        );

        press(&mut by_keys, KeyCode::Char('k'));
        mouse(&mut by_wheel, MouseEventKind::ScrollUp, at);
        assert_eq!(
            by_wheel.spaces.shown().selected,
            by_keys.spaces.shown().selected
        );
    }

    #[test]
    fn the_wheel_over_another_column_chooses_its_first_card() {
        let mut app = drawn(132, 40);
        let at = middle_of(&app, 2);

        mouse(&mut app, MouseEventKind::ScrollDown, at);

        assert_eq!(
            app.spaces.shown().selected,
            Some(id(6)),
            "the newest of Working"
        );
    }

    #[test]
    fn the_wheel_over_the_list_moves_like_j_and_k() {
        let mut by_keys = drawn(80, 24);
        let mut by_wheel = drawn(80, 24);

        for _ in 0..3 {
            press(&mut by_keys, KeyCode::Char('j'));
            mouse(&mut by_wheel, MouseEventKind::ScrollDown, (10, 10));
        }
        press(&mut by_keys, KeyCode::Char('k'));
        mouse(&mut by_wheel, MouseEventKind::ScrollUp, (10, 10));

        assert_eq!(
            by_wheel.spaces.shown().selected,
            by_keys.spaces.shown().selected
        );
    }

    fn ctrl(app: &mut App, letter: char) {
        let code = KeyCode::Char(letter);
        key(app, code, KeyModifiers::CONTROL, KeyEventKind::Press);
    }

    /// Eight tasks in one column.
    fn column(width: u16, height: u16) -> App {
        let tasks = (1..=8).map(|id| task(id, TaskState::Running, "started", id));
        let mut app = app(Scheme::Dark, tasks.collect());
        render(&mut app, width, height);
        app
    }

    #[test]
    fn g_goes_to_the_first_and_shift_g_to_the_last_and_ctrl_d_and_u_move_three() {
        for size in [(132, 40), (80, 24)] {
            let mut app = column(size.0, size.1);
            // The newest is the first.
            assert_eq!(app.spaces.shown().selected, Some(id(8)));
            let mut seen = Vec::new();
            let mut note = |app: &App| seen.push(app.spaces.shown().selected.unwrap().get());

            for letter in ['u', 'd', 'd', 'd', 'd', 'u'] {
                ctrl(&mut app, letter);
                note(&app);
            }
            for keys in ["G", "G", "gg", "gg", "g"] {
                type_keys(&mut app, keys);
                note(&app);
            }
            for code in [KeyCode::End, KeyCode::Home] {
                press(&mut app, code);
                note(&app);
            }

            assert_eq!(seen, [8, 5, 2, 1, 1, 4, 1, 1, 8, 8, 8, 1, 8], "{size:?}");
        }
    }

    #[test]
    fn the_new_keys_of_the_board_do_nothing_without_a_task() {
        let mut app = app(Scheme::Dark, vec![]);
        let empty = text(&render(&mut app, 132, 40));

        type_keys(&mut app, "ggGN");
        ctrl(&mut app, 'd');
        ctrl(&mut app, 'u');

        assert_eq!(app.spaces.shown().selected, None);
        assert_eq!(text(&render(&mut app, 132, 40)), empty);
    }

    /// A screen by its name, and how to make it.
    type Made = (&'static str, Box<dyn Fn() -> App>);

    /// The screens that have buttons.
    fn with_buttons() -> Vec<Made> {
        let opened = |keys: &'static str| {
            move || {
                let (tasks, _) = like_the_design();
                let mut app = app(Scheme::Dark, tasks);
                render(&mut app, 132, 40);
                // A failed task, whose log has two streams.
                app.spaces.shown_mut().select(id(17));
                let overview = app.spaces.shown().selected_task().unwrap().clone();
                let results = checked(results(&overview), "test", 1, OnFail::Fail);
                let read =
                    |_: &Source| ["the output, 1\nthe output, 2\n".to_owned(), "x".to_owned()];
                open(&mut app, results, &read);
                type_keys(&mut app, keys);
                press(&mut app, KeyCode::Enter);
                if !keys.ends_with('l') {
                    press(&mut app, KeyCode::Char('h'));
                }
                app
            }
        };
        vec![
            ("the board", Box::new(|| drawn(132, 40))),
            ("the list", Box::new(|| drawn(80, 24))),
            ("no task", Box::new(|| app(Scheme::Dark, vec![]))),
            (
                "after a search",
                Box::new(|| {
                    let mut app = drawn(132, 40);
                    type_keys(&mut app, "/exit");
                    press(&mut app, KeyCode::Enter);
                    app
                }),
            ),
            (
                "the question",
                Box::new(|| {
                    let mut app = drawn(132, 40);
                    press(&mut app, KeyCode::Char('q'));
                    app
                }),
            ),
            ("the details", Box::new(opened(""))),
            ("the text", Box::new(opened("l"))),
            ("the details after a search", Box::new(opened("/output"))),
        ]
    }

    #[test]
    fn a_click_on_a_button_does_the_same_as_its_key() {
        let mut names = std::collections::BTreeSet::new();
        for (name, make) in with_buttons() {
            let size = if name == "the list" {
                (80, 24)
            } else {
                (132, 40)
            };
            let mut first = make();
            render(&mut first, size.0, size.1);
            let buttons = first.hits.buttons();
            assert!(!buttons.is_empty(), "{name}");
            for (area, key) in buttons {
                for at in [area.x, area.right() - 1] {
                    let mut by_key = make();
                    let mut by_mouse = make();
                    let before = render(&mut by_key, size.0, size.1);
                    render(&mut by_mouse, size.0, size.1);

                    by_key.event(Event::Key(key));
                    click(&mut by_mouse, (at, area.y));
                    // The pointer is not part of what a button does.
                    by_mouse.pointer = None;

                    let after = render(&mut by_key, size.0, size.1);
                    let what = format!("{name}: {:?}", key.code);
                    assert_eq!(render(&mut by_mouse, size.0, size.1), after, "{what}");
                    assert_eq!(by_mouse.leave, by_key.leave, "{what}");
                    assert!(after != before || by_key.leave, "{what} does something");
                    names.insert(format!("{:?}", key.code));
                }
            }
        }
        let names: Vec<String> = names.into_iter().collect();
        assert_eq!(
            names,
            [
                "Char(' ')",
                "Char('?')",
                "Char('D')",
                "Char('O')",
                "Char('T')",
                "Char('c')",
                "Char('e')",
                "Char('f')",
                "Char('i')",
                "Char('n')",
                "Char('o')",
                "Char('q')",
                "Char('t')",
                "Enter",
                "Tab"
            ]
        );
    }

    #[test]
    fn a_click_anywhere_does_the_same_as_without_copying_and_copies_nothing() {
        let mut screens = with_buttons();
        let talking = || talking_like_the_design(Scheme::Dark, (132, 40));
        screens.push(("a conversation", Box::new(talking)));
        screens.push(("the projects", Box::new(|| managing(Scheme::Dark))));
        for (name, make) in screens {
            let clicked = |copies: bool, (x, y): (u16, u16)| {
                let mut app = make();
                app.clipboard.copies = copies;
                render(&mut app, 132, 40);
                mouse(&mut app, MouseEventKind::Down(MouseButton::Left), (x, y));
                render(&mut app, 132, 40);
                mouse(&mut app, MouseEventKind::Up(MouseButton::Left), (x, y));
                assert_eq!(app.clipboard.take(), None, "{name}: {x}, {y}");
                let sent = format!("{:?} {:?}", app.to_session, app.asks);
                (render(&mut app, 132, 40), sent, app.leave)
            };
            let mut app = make();
            render(&mut app, 132, 40);
            let buttons = app.hits.buttons().into_iter();
            let buttons = buttons.map(|(area, _)| (area.x, area.y));
            let grid = (0..40)
                .step_by(6)
                .flat_map(|y| (y % 5..132).step_by(29).map(move |x| (x, y)));
            for at in buttons.chain(grid).collect::<Vec<_>>() {
                assert!(clicked(true, at) == clicked(false, at), "{name}: {at:?}");
            }
        }
    }

    #[test]
    fn the_results_of_the_chosen_task_are_read_for_the_board_and_not_again_for_the_details() {
        let mut app = drawn(132, 40);
        let wanted = app.wanted().unwrap();
        assert_eq!((wanted.task, wanted.source), (id(4), None));

        press(&mut app, KeyCode::Char('j'));
        assert_eq!(app.wanted().unwrap().task, id(5));

        let overview = app.spaces.shown().selected_task().unwrap().clone();
        give_results(&mut app, results(&overview));
        let revision = app.wanted().unwrap().revision;
        press(&mut app, KeyCode::Enter);
        let wanted = app.wanted().unwrap();
        assert_eq!((wanted.task, wanted.revision), (id(5), revision));
        assert!(!text(&render(&mut app, 132, 40)).contains("Reading the results"));

        press(&mut app, KeyCode::Char('q'));
        put(&mut app, overview);
        assert_ne!(
            app.wanted().unwrap().revision,
            revision,
            "it may be another"
        );

        render(&mut app, 80, 24);
        assert_eq!(app.wanted(), None, "the list has no box");
    }
}
