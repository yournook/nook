//! Two keys one after the other: the first one waits, and the last row names what can follow.
//! `talk` on the board waits too, for the key that says to whom.
//!
//! Any other key, a click elsewhere, and pasted text end it and do nothing else. It waits without a
//! limit, because the row says that it does.

use nook_core::protocol::LeadKey;
use nook_core::ui_settings::{Key, KeyAction, Screen};
use ratatui::crossterm::event::{KeyCode, KeyEvent};
use ratatui::layout::Rect;

use crate::app::{App, Bottom};
use crate::closed;
use crate::input::Top;
use crate::keys::{Press, named};
use crate::parts::Button;
use crate::project_group::{Card, Entry};
use crate::talk_to::TalkTo;
use crate::theme::Hue;
use crate::ui::{Area, Does, Ui};

/// What is before the names of those who can be talked to.
const ASKS: &str = " talk to ";

/// What the first of two keys was pressed for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FirstKey {
    /// Nothing follows a `talk` without a key, so that only a click answers.
    key: Option<Key>,
    /// Whether it is `talk`, which asks for one of `to`.
    asks: bool,
    screen: Screen,
    chosen: Chosen,
    /// Who was there to talk to on the board. What is chosen can change meanwhile, but these keys
    /// stay with those that the row names.
    to: Option<TalkTo>,
    /// Whether the question to leave was there, which the same two keys answer.
    leaves: bool,
}

/// What a key is for where it is pressed.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Chosen {
    task: Option<Card>,
    /// In the list of the closed tasks, which has conversations too.
    row: Option<closed::Chosen>,
    shown: Entry,
    lead: Option<LeadKey>,
}

impl App {
    fn chosen_there(&self) -> Chosen {
        Chosen {
            task: self.current_card(),
            row: { self.closed.as_ref() }.and_then(|closed| closed.selected.clone()),
            shown: self.spaces.shown_entry(),
            lead: self.lead.as_ref().map(|lead| lead.of.clone()),
        }
    }

    /// What `event` begins here, if another key has to follow it. `leaves` is whether the question
    /// to leave was there.
    pub(crate) fn begins(&self, event: KeyEvent, leaves: bool) -> Option<FirstKey> {
        if self.types_to_the_lead() {
            // Only a click on a button for a key of the lead comes here then.
            return None;
        }
        let (key, screen) = (named(event)?, self.screen()?);
        let asks = screen == Screen::Board && self.action_of(event) == Some(KeyAction::Talk);
        let is_first = asks || !self.after(screen, key).is_empty();
        is_first.then(|| self.first_key(Some(key), asks, leaves))
    }

    fn first_key(&self, key: Option<Key>, asks: bool, leaves: bool) -> FirstKey {
        let screen = self.in_front();
        FirstKey {
            key,
            asks,
            screen,
            chosen: self.chosen_there(),
            to: (screen == Screen::Board).then(|| self.who_is_there()),
            leaves,
        }
    }

    /// `talk` on the board asks who it is for.
    pub(crate) fn ask_who_to_talk_to(&mut self) {
        let key = self.keys().of(KeyAction::Talk).first().map(|it| it.first);
        self.bottom = Bottom::Waits(self.first_key(key, true, false));
    }

    /// Whether the window and the board are still those where `first` was pressed.
    fn is_where_it_was(&self, first: &FirstKey) -> bool {
        self.in_front() == first.screen && self.spaces.shown_entry() == first.chosen.shown
    }

    /// What can follow `first` now, with the keys in use. Nothing does if what it was pressed for
    /// is not there anymore, so that the second key is not for something else.
    fn follows(&self, first: &FirstKey) -> Vec<(Key, KeyAction)> {
        let Some(key) = first.key.filter(|_| self.is_where_it_was(first)) else {
            return Vec::new();
        };
        let is_same = self.chosen_there() == first.chosen;
        let mut all = self.after(first.screen, key);
        all.retain(
            |(_, action)| match TalkTo::has(first.to.as_ref(), *action) {
                Some(is_there) => is_there,
                None => is_same,
            },
        );
        all
    }

    /// Does what `event` does after `first`, if anything.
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
        match first.to {
            Some(to) if TalkTo::has(Some(&to), action).is_some() => self.talk_to(to, action),
            _ if action == KeyAction::Leave && first.leaves => self.leave = true,
            _ => self.perform(action),
        }
    }

    /// Does what a click does while a first key waits: what a name in the row says, or nothing.
    /// Returns whether one waited.
    pub(crate) fn click_after(&mut self, does: &Does) -> bool {
        if self.top() != Top::Waits {
            return false;
        }
        let before = std::mem::replace(&mut self.bottom, Bottom::Keys);
        if let (Bottom::Waits(first), Does::Action(action)) = (before, does) {
            let mut all = self.follows(&first).into_iter();
            // A name can be clicked without a key too.
            let answers = first.asks
                && self.is_where_it_was(&first)
                && TalkTo::has(first.to.as_ref(), *action) == Some(true);
            if answers || all.any(|(_, it)| it == *action) {
                self.do_after(first, *action);
            }
        }
        true
    }

    /// Draws in `row` what can follow `first`.
    pub(crate) fn draw_what_follows(&self, first: &FirstKey, ui: &mut Ui<'_>, mut row: Rect) {
        ui.fill(row, Hue::Panel);
        // A click beside the names ends it.
        ui.hits.push((row, Does::Nothing));
        let style = ui.theme().fg(Hue::Dim);
        let before = match first.key {
            Some(key) if !first.asks => format!(" {key} "),
            _ => ASKS.to_owned(),
        };
        ui.put_next(&mut row, &before, style);
        row.take_left(1);
        let follows = self.follows(first);
        let label = |action| {
            let mut all = follows.iter();
            let found = all.find(|(_, it)| *it == action);
            found.map(|(key, _)| key.to_string())
        };
        let cancel = Button::new(KeyCode::Esc, "esc", "cancel");
        // Each has an empty cell after it, and that of the last one can hang over the edge.
        let room = row.width + 1;
        let there = self.is_where_it_was(first);
        let mut all = match first.to.as_ref().filter(|_| there) {
            Some(to) => self.buttons_to_talk(to, first.asks, label, room, &cancel),
            None => Vec::new(),
        };
        // `esc` always has its place, so the others get what is left.
        let taken = all.iter().chain([&cancel]);
        let mut left = room.saturating_sub(taken.map(|it| it.width() + 1).sum());
        for (key, action) in &follows {
            if TalkTo::has(first.to.as_ref(), *action).is_none() {
                let name = action.verb().replace('_', " ");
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
