//! Two keys one after the other. `talk` and `terminal` on the board wait too, for the key that says
//! for what.
//!
//! Any other key, a click elsewhere, and pasted text end it and do nothing else. It waits without a
//! limit, because the last row says that it does.

use nook_words::say;

use crate::app::{App, Bottom};
use crate::console::Whom;
use crate::input::Top;
use crate::keys::{Press, named};
use crate::parts::Button;
use crate::project_group::{Card, Entry};
use crate::talk_to::There;
use crate::text::sentence;
use crate::theme::Hue;
use crate::ui::{Area, Does, Ui};
use nook_client::ui_settings::{Key, KeyAction, Screen};

use ratatui::crossterm::event::{KeyCode, KeyEvent};
use ratatui::layout::Rect;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FirstKey {
    /// `None` for one that `asks` without a key, which only a click answers.
    key: Option<Key>,
    /// `talk` or `terminal`, which asks for something of `there`.
    asks: Option<KeyAction>,
    screen: Screen,
    chosen: Chosen,
    /// What is chosen can change meanwhile, but the keys stay with those that the row names.
    there: Option<There>,
    /// Whether the question to leave was there, which the same two keys answer.
    leaves: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Chosen {
    task: Option<Card>,
    shown: Entry,
    console: Option<Whom>,
}

impl App {
    fn chosen_there(&self) -> Chosen {
        Chosen {
            task: self.current_card(),
            shown: self.spaces.shown_entry(),
            console: self.console.as_ref().map(|it| it.whom.clone()),
        }
    }

    pub(crate) fn begins(&self, event: KeyEvent, leaves: bool) -> Option<FirstKey> {
        if self.types_in_the_console() {
            // Only a click on a button for a key of the window comes here then.
            return None;
        }
        let (key, screen) = (named(event)?, self.screen()?);
        let asks = self.action_of(event).filter(|action| action.asks(screen));
        let is_first = asks.is_some() || !self.after(screen, key).is_empty();
        is_first.then(|| self.first_key(Some(key), asks, leaves))
    }

    fn first_key(&self, key: Option<Key>, asks: Option<KeyAction>, leaves: bool) -> FirstKey {
        let screen = self.in_front();
        FirstKey {
            key,
            asks,
            screen,
            chosen: self.chosen_there(),
            there: (screen == Screen::Board).then(|| self.what_is_there()),
            leaves,
        }
    }

    /// For an action that [asks](KeyAction::asks) on the board.
    pub(crate) fn ask_for_what(&mut self, action: KeyAction) {
        let key = self.keys().of(action).first().map(|it| it.first);
        self.bottom = Bottom::Waits(self.first_key(key, Some(action), false));
    }

    fn is_where_it_was(&self, first: &FirstKey) -> bool {
        self.in_front() == first.screen && self.spaces.shown_entry() == first.chosen.shown
    }

    /// Nothing does if what it was pressed for is not there anymore, so that the second key is not
    /// for something else.
    fn follows(&self, first: &FirstKey) -> Vec<(Key, KeyAction)> {
        let Some(key) = first.key.filter(|_| self.is_where_it_was(first)) else {
            return Vec::new();
        };
        let is_same = self.chosen_there() == first.chosen;
        let mut all = self.after(first.screen, key);
        all.retain(
            |(_, action)| match There::has(first.there.as_ref(), *action) {
                Some(is_there) => is_there,
                None => is_same,
            },
        );
        all
    }

    pub(crate) fn second_key(&mut self, first: FirstKey, event: KeyEvent) {
        let key = named(event);
        let all = self.follows(&first);
        if let Some((_, action)) = all.into_iter().find(|(it, _)| Some(*it) == key) {
            return self.do_after(first, action);
        }
        // A key that is held comes again and again, and still waits when it is let go.
        let again = self.begins(event, first.leaves);
        match again.filter(|again| again.key == first.key) {
            Some(again) => self.bottom = Bottom::Waits(again),
            None => self.other_key(event.code),
        }
    }

    fn do_after(&mut self, first: FirstKey, action: KeyAction) {
        match first.there {
            Some(there) if There::has(Some(&there), action).is_some() => self.answer(there, action),
            _ if action == KeyAction::Leave && first.leaves => self.leave = true,
            _ => self.perform(action),
        }
    }

    /// Returns whether a first key waited.
    pub(crate) fn click_after(&mut self, does: &Does) -> bool {
        if self.top() != Top::Waits {
            return false;
        }
        let before = std::mem::replace(&mut self.bottom, Bottom::Keys);
        if let (Bottom::Waits(first), Does::Action(action)) = (before, does) {
            let mut all = self.follows(&first).into_iter();
            let answers = first.asks.is_some()
                && action.answers() == first.asks
                && self.is_where_it_was(&first)
                && There::has(first.there.as_ref(), *action) == Some(true);
            if answers || all.any(|(_, it)| it == *action) {
                self.do_after(first, *action);
            }
        }
        true
    }

    pub(crate) fn draw_what_follows(&self, first: &FirstKey, ui: &mut Ui<'_>, mut row: Rect) {
        ui.fill(row, Hue::Panel);
        ui.hits.push((row, Does::Nothing));
        let style = ui.theme().fg(Hue::Dim);
        let before = match (first.asks, first.key) {
            (Some(KeyAction::Terminal), _) => {
                format!(" {} ", say!("Open a terminal in", as "then their names"))
            }
            (Some(_), _) | (None, None) => {
                format!(" {} ", say!("Talk to", as "then their names"))
            }
            (None, Some(key)) => format!(" {key} "),
        };
        ui.put_next(&mut row, &before, style);
        row.take_left(1);
        let follows = self.follows(first);
        let label = |action| {
            let mut all = follows.iter();
            let found = all.find(|(_, it)| *it == action);
            found.map(|(key, _)| key.to_string())
        };
        let cancel = Button::new(KeyCode::Esc, "esc", say!("Cancel"));
        // Each has an empty cell after it, and that of the last one can hang over the edge.
        let room = row.width + 1;
        let there = self.is_where_it_was(first);
        let mut all = match first.there.as_ref().filter(|_| there) {
            Some(there) => self.buttons_for_what(there, first.asks, label, room, &cancel),
            None => Vec::new(),
        };
        // `esc` always has its place, so the others get what is left.
        let taken = all.iter().chain([&cancel]);
        let mut left = room.saturating_sub(taken.map(|it| it.width() + 1).sum());
        for (key, action) in &follows {
            if There::has(first.there.as_ref(), *action).is_none() {
                let name = sentence(&action.verb().replace('_', " "));
                let button = Button::new(Press::Do(*action), key.to_string(), name);
                if button.width() < left {
                    left -= button.width() + 1;
                    all.push(button);
                }
            }
        }
        all.push(cancel);
        ui.buttons(row, &all);
    }
}
