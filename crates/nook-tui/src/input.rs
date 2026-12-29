//! What the keys, the mouse and pasted text do.

use ratatui::crossterm::event::{
    Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use ratatui::layout::{Position, Rect};
use unicode_normalization::UnicodeNormalization;

use crate::action::Action;
use crate::app::{App, Bottom, Group, LeaveKey};
use crate::closed::Chosen;
use crate::details::{Details, Pane};
use crate::field::{Field, Typed};
use crate::form::Purpose;
use crate::help::Topic;
use crate::project_form::Change;
use crate::project_group::{Card, Digits};
use crate::select::Place;
use crate::then::of_key;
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
    /// The conversation with a lead, also over the list of projects.
    Lead,
    /// The list of projects, while it has the keys.
    Projects,
    /// The field in the last row.
    Field,
    /// The question who `i` talks to.
    TalkTo,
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
        let is_nothing = match &event {
            Event::Key(key) => key.kind == KeyEventKind::Release,
            Event::Mouse(mouse) => {
                matches!(mouse.kind, MouseEventKind::Moved | MouseEventKind::Up(_))
            }
            Event::Paste(_) => false,
            Event::FocusGained | Event::FocusLost | Event::Resize(..) => true,
        };
        if let Some(closed) = self.closed.as_mut().filter(|_| !is_nothing) {
            closed.is_untouched = false;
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
            _ if self.lead.is_some() => Top::Lead,
            _ if self.list_has_keys() => Top::Projects,
            Bottom::Find(_) | Bottom::Command(_) => Top::Field,
            Bottom::TalkTo(_) => Top::TalkTo,
            _ if self.talk.is_some() => Top::Talk,
            _ if self.details.is_some() => Top::Details,
            _ if self.closed.is_some() => Top::Closed,
            _ => Top::Board,
        }
    }

    /// Does what `key` does on the screen that is shown.
    pub(crate) fn key(&mut self, mut key: KeyEvent) {
        let control = key.modifiers == KeyModifiers::CONTROL;
        let digits = self.take_digits(control);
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
        if digits.is_none() || !matches!(key.code, KeyCode::Char('0'..='9')) {
            // The user stays on a board that they may only have passed until now.
            self.look_at_the_board();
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
        let before = if top == Top::Field {
            None
        } else {
            Some(std::mem::replace(&mut self.bottom, Bottom::Keys))
        };
        // With exact keys, `ctrl+c` on a Russian keyboard is a letter of its script too.
        let other_script = matches!(key.code, KeyCode::Char(char) if !char.is_ascii());
        let modified = modified && !other_script;
        match top {
            Top::Help(topic) => self.help_key(topic, key),
            Top::Usage => self.usage_key(key),
            Top::Number => self.number_key(key),
            Top::Agree => self.agree_key(key),
            Top::Form => self.form_key(key),
            Top::Behind => self.behind_key(key),
            Top::ProjectForm => self.project_form_key(key),
            Top::NewProject => self.new_project_key(key),
            Top::Projects | Top::Board if modified && control => {
                self.projects_control(key.code, digits);
            }
            Top::Projects => self.projects_key(key, digits),
            Top::Field => self.field_key(key),
            Top::Lead if modified && control => self.lead_control(key.code),
            Top::Talk if modified && control => self.talk_control(key.code),
            Top::Details | Top::Closed if modified && control => self.half_page(key.code),
            _ if modified => {}
            Top::Lead => self.lead_key(key.code),
            Top::TalkTo => {
                if let Some(Bottom::TalkTo(to)) = before {
                    self.talk_to_key(to, key);
                }
            }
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
            KeyCode::Char('i') => self.ask_who_to_talk_to(),
            KeyCode::Char('v') => self.open_closed(),
            KeyCode::Char('u') => self.open_usage(),
            KeyCode::Char('A') => self.open_waiting_issues(),
            KeyCode::Char('S') => self.read_issues_now(),
            KeyCode::Char('b') => self.switch_the_list(),
            KeyCode::Char(digit @ '0'..='9') => self.number_on_the_board(typed, digit),
            KeyCode::Char('n') if self.search.is_some() => self.find_again(true),
            KeyCode::Char('N') => self.find_again(false),
            code => self.common_key(code),
        }
    }

    /// The keys that do the same on the board, in the details, and in a conversation. Only on the
    /// board, `i` asks first who it is for.
    pub(crate) fn common_key(&mut self, code: KeyCode) {
        let KeyCode::Char(char) = code else {
            return;
        };
        match char {
            ' ' => self.open_menu(),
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
                let needs_you = overview.and_then(|it| self.needs_you(it));
                if let Some(action) = of_key(char, overview, needs_you) {
                    self.act(action, "");
                }
            }
        }
    }

    /// `ctrl+d` and `ctrl+u` move the text of the details, whichever part has the
    /// keys, on the board by some cards, and in the list of the closed tasks by half of
    /// its height.
    pub(crate) fn half_page(&mut self, code: KeyCode) {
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
        let reads = { self.details.as_ref() }.is_some_and(|details| details.pane == Pane::Text);
        if key.code == KeyCode::Enter && (reads && self.show_next_reason() || self.follow_item()) {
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
                } else if finds && self.kept().is_some() {
                    self.find_in_kept(Some(&text), true);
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
        self.look_at_the_board();
        if self.top() == Top::TalkTo && !matches!(does, Does::Key(_)) {
            // It only takes the question back.
            self.bottom = Bottom::Keys;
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
            Does::Task(card) if self.closed.is_some() => self.select_closed(Chosen::Task(card)),
            Does::Task(card) => self.choose(card),
            Does::Kept(lead, number) => self.click_kept(Chosen::Talk(lead, number)),
            Does::Item(at) => {
                if let Some(details) = &mut self.details {
                    details.pane = Pane::List;
                    details.choose(at);
                }
                self.follow_item();
            }
            Does::NextReason => {
                self.show_next_reason();
            }
            Does::Pane(pane) => self.choose_pane(pane),
            Does::Text(Place::Note | Place::Text) => self.choose_pane(Pane::Text),
            Does::Changes | Does::Text(Place::Changes) => self.choose_changes(),
            Does::Page => self.open_page_of_window(),
            Does::Topic(topic) => self.help = Some(topic),
            Does::Entry(key) => self.choose_entry(key),
            Does::Leave => self.leave_dialog(),
            Does::GroupRow(has_keys) => self.choose_group_row(has_keys),
            Does::LeadMay(part, at) => self.choose_lead_may(part, at),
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
            Top::Lead => self.leave_lead(),
            _ if self.talk.is_some() => self.leave_talk(),
            _ if self.details.is_some() => self.details = None,
            _ if self.leave_kept() => {}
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
            Top::Closed if self.kept().is_some() => return self.scroll_kept(rows),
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
mod tests;
