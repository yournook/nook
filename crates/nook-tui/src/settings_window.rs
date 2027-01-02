//! The window in which a person changes the settings and the keys. What it has, and what a change
//! makes of the file, is said by [`nook_client::ui_settings`], as for the app.

use std::collections::BTreeMap;

use nook_client::ui_settings::{
    Change, Differs, InUse, Key, KeyName, Look, Part, Pressed, Row, Sequence, Setting, Settings,
    Switch, Switches, Turned, Value, What,
};
use nook_words::say;

use crate::app::{App, Bottom};
use crate::field::{Field, Typed};
use crate::input::letter_hint;
use crate::keys::named;
use crate::parts::control;

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

/// How far a page goes.
const PAGE: isize = 10;

#[derive(Debug, Default)]
#[cfg_attr(test, derive(Clone))]
pub(crate) struct SettingsWindow {
    /// The file, as it counts since the last change of it.
    pub(crate) file: Option<Look>,
    pub(crate) open: Option<Open>,
    /// What the person has changed, until it is written.
    pub(crate) changes: Vec<Change>,
}

#[derive(Debug)]
#[cfg_attr(test, derive(Clone))]
pub(crate) struct Open {
    pub(crate) settings: Settings,
    pub(crate) part: Part,
    at: usize,
    pub(crate) first: usize,
    /// Only for the keys.
    pub(crate) find: Option<Field>,
    /// The field has the keys.
    pub(crate) is_typing: bool,
    pub(crate) over: Option<Over>,
    pub(crate) error: Option<String>,
    /// What each is now, or why that cannot be read. Empty before they were read.
    pub(crate) switches: BTreeMap<Switch, Result<Turned, String>>,
    /// The person has turned this one on or off, until that is done.
    turns: Option<(Switch, bool)>,
}

/// What takes the place of the rows until it is done.
#[derive(Debug)]
#[cfg_attr(test, derive(Clone))]
pub(crate) enum Over {
    Choices {
        setting: Setting,
        at: usize,
    },
    /// The next key is for this action.
    Press {
        name: KeyName,
        /// Beside the keys that it has.
        also: bool,
        first: Option<Key>,
        /// Why the last one cannot be.
        refused: Option<String>,
    },
    Taken {
        name: KeyName,
        says: String,
        change: Change,
    },
    /// What a change of many things would do.
    Shows {
        change: Change,
        differs: Vec<Differs>,
        first: usize,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Item {
    Row(Row),
    Switch(Switch),
    TakeOver,
    AllKeysToDefault,
}

impl Open {
    fn new(file: &Look, in_use: &InUse) -> Self {
        Self {
            settings: Settings::new(file, in_use),
            part: Part::General,
            at: 0,
            first: 0,
            find: None,
            is_typing: false,
            over: None,
            error: None,
            switches: BTreeMap::new(),
            turns: None,
        }
    }

    pub(crate) fn items(&self) -> Vec<Item> {
        let rows = match &self.find {
            Some(field) if self.part == Part::Keys => self.settings.find(field.text()),
            _ => self.settings.rows(self.part),
        };
        let last = match self.part {
            Part::General => {
                let switches = Switch::ALL.map(Item::Switch).into_iter();
                switches.chain([Item::TakeOver]).collect()
            }
            Part::Keys if self.find.is_none() => vec![Item::AllKeysToDefault],
            _ => Vec::new(),
        };
        rows.into_iter().map(Item::Row).chain(last).collect()
    }

    pub(crate) fn at(&self, count: usize) -> usize {
        self.at.min(count.saturating_sub(1))
    }

    pub(crate) fn chosen(&self) -> Option<Item> {
        let mut items = self.items();
        let at = self.at(items.len());
        (at < items.len()).then(|| items.swap_remove(at))
    }

    fn chosen_row(&self) -> Option<Row> {
        match self.chosen()? {
            Item::Row(row) if !row.is_fixed => Some(row),
            _ => None,
        }
    }

    fn step(&mut self, steps: isize) {
        if let Some(Over::Choices { setting, at }) = &mut self.over {
            *at = moved(*at, steps, setting.choices().len());
        } else if let Some(Over::Shows { first, differs, .. }) = &mut self.over {
            *first = moved(*first, steps, differs.len());
        } else if self.over.is_none() {
            let count = self.items().len();
            self.at = moved(self.at(count), steps, count);
        }
    }

    fn show(&mut self, part: Part) {
        (self.part, self.at, self.first) = (part, 0, 0);
        (self.find, self.is_typing) = (None, false);
    }

    fn step_part(&mut self, forward: bool) {
        let count = Part::ALL.len();
        let at = self.part as usize + if forward { 1 } else { count - 1 };
        self.show(Part::ALL[at % count]);
    }

    /// The row stays the chosen one, also if there are more or fewer before it.
    fn take(&mut self, file: &Look, in_use: &InUse) {
        let chosen = self.chosen();
        // It was about the file from before.
        self.error = None;
        self.settings = Settings::new(file, in_use);
        let what = |item: &Item| match item {
            Item::Row(row) => Some(row.what),
            Item::Switch(_) | Item::TakeOver | Item::AllKeysToDefault => None,
        };
        if let Some(wanted) = chosen.as_ref().map(what) {
            let mut items = self.items().into_iter();
            self.at = items.position(|it| what(&it) == wanted).unwrap_or(self.at);
        }
        // Nobody agrees to something else than what is on the screen.
        if let Some(Over::Shows { change, .. }) =
            self.over.take_if(|it| matches!(it, Over::Shows { .. }))
        {
            self.show_before(change);
        }
    }

    /// Returns what the person has changed by this.
    fn go_on(&mut self) -> Option<Change> {
        match self.chosen()? {
            Item::Switch(switch) => {
                let now = { self.switches.get(&switch) }.and_then(|now| now.as_ref().ok());
                self.turns = now.map(|now| (switch, !now.is_on));
            }
            Item::TakeOver => self.show_before(Change::TakeOver),
            Item::AllKeysToDefault => self.show_before(Change::AllKeysToDefault),
            Item::Row(row) if row.is_fixed => {}
            Item::Row(row) => match row.what {
                What::Keys(name) => self.wait_for_a_key(name, false),
                What::Setting(setting) => {
                    let turned = self.settings.turned(setting);
                    if turned.is_none() {
                        let now = self.settings.in_use().value(setting);
                        let mut choices = setting.choices().into_iter();
                        let at = choices.position(|it| it == now).unwrap_or(0);
                        self.over = Some(Over::Choices { setting, at });
                    }
                    return turned;
                }
            },
        }
        None
    }

    fn show_before(&mut self, change: Change) {
        match self.settings.preview(&change) {
            Ok(differs) => {
                self.over = Some(Over::Shows {
                    change,
                    differs,
                    first: 0,
                });
            }
            Err(why) => self.error = Some(why),
        }
    }

    fn wait_for_a_key(&mut self, name: KeyName, also: bool) {
        self.over = Some(Over::Press {
            name,
            also,
            first: None,
            refused: None,
        });
    }

    fn take_pressed(&mut self, name: KeyName, pressed: Pressed) -> Option<Change> {
        match pressed {
            Pressed::Free(change) => {
                self.over = None;
                return Some(change);
            }
            Pressed::Taken { says, change } => {
                self.over = Some(Over::Taken { name, says, change });
            }
            Pressed::Not(why) => {
                if let Some(Over::Press { refused, first, .. }) = &mut self.over {
                    (*refused, *first) = (Some(why), None);
                } else {
                    self.error = Some(why);
                }
            }
        }
        None
    }

    fn key_for_an_action(&mut self, event: KeyEvent) -> Option<Change> {
        let Some(Over::Press {
            name, also, first, ..
        }) = &mut self.over
        else {
            return None;
        };
        let (name, also, before) = (*name, *also, *first);
        let key = named(event)?;
        let keys = match before {
            // Only the first one, which something else has then.
            Some(before) if event.code == KeyCode::Enter => before.into(),
            Some(before) => Sequence {
                first: before,
                then: Some(key),
            },
            None if self.settings.needs_second(name, key) => {
                *first = Some(key);
                return None;
            }
            None => key.into(),
        };
        let pressed = self.settings.press(name, keys, also);
        self.take_pressed(name, pressed)
    }

    fn key_over(&mut self, key: KeyEvent) -> Option<Change> {
        if key.code == KeyCode::Esc {
            self.over = None;
            return None;
        }
        if matches!(self.over, Some(Over::Press { .. })) {
            return self.key_for_an_action(key);
        }
        if let Some(steps) = steps_of(key) {
            self.step(steps);
            return None;
        }
        match key.code {
            KeyCode::Char('q') => self.over = None,
            KeyCode::Enter | KeyCode::Char(' ') => return self.agree(),
            _ => {}
        }
        None
    }

    /// To what is over the rows.
    fn agree(&mut self) -> Option<Change> {
        match self.over.take()? {
            Over::Choices { setting, at } => {
                let value: Value = *setting.choices().get(at)?;
                let is_new = value != self.settings.in_use().value(setting);
                is_new.then_some(Change::Set(setting, value))
            }
            Over::Taken { change, .. } => Some(change),
            Over::Shows {
                change, differs, ..
            } => (!differs.is_empty()).then_some(change),
            Over::Press { .. } => None,
        }
    }

    fn key(&mut self, key: KeyEvent) -> Option<Change> {
        if let Some(steps) = steps_of(key) {
            self.step(steps);
            return None;
        }
        let row = self.chosen_row();
        let name = row.as_ref().and_then(|row| match row.what {
            What::Keys(name) => Some(name),
            What::Setting(_) => None,
        });
        let finds = key.code == KeyCode::Char('/') || key == control('f');
        match key.code {
            _ if finds && self.part == Part::Keys => {
                self.find = Some(self.find.take().unwrap_or_else(Field::line));
                self.is_typing = true;
            }
            KeyCode::Char(_) if has_control(key) => {}
            KeyCode::Enter | KeyCode::Char(' ') => return self.go_on(),
            KeyCode::Tab | KeyCode::Right | KeyCode::Char('l') => self.step_part(true),
            KeyCode::BackTab | KeyCode::Left | KeyCode::Char('h') => self.step_part(false),
            KeyCode::Char('o') => return row?.for_one_or_both(),
            KeyCode::Char('+') => {
                if let Some(name) = name {
                    self.wait_for_a_key(name, true);
                }
            }
            KeyCode::Char('d') => {
                let name = name.filter(|_| !row.is_some_and(|row| row.is_default))?;
                let pressed = self.settings.to_default(name);
                return self.take_pressed(name, pressed);
            }
            _ => {}
        }
        None
    }

    fn typed(&mut self, key: KeyEvent) {
        let Some(field) = &mut self.find else {
            return;
        };
        match (field.key(key), key.code) {
            (Typed::Close, _) => (self.find, self.is_typing) = (None, false),
            (Typed::Send, _) | (_, KeyCode::Down) => self.is_typing = false,
            (Typed::Editing, _) => {}
        }
        (self.at, self.first) = (0, 0);
    }
}

fn moved(at: usize, steps: isize, count: usize) -> usize {
    at.saturating_add_signed(steps).min(count.saturating_sub(1))
}

fn has_control(key: KeyEvent) -> bool {
    (key.modifiers).intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
}

fn steps_of(key: KeyEvent) -> Option<isize> {
    Some(match key.code {
        _ if key == control('d') => PAGE,
        _ if key == control('u') => -PAGE,
        _ if has_control(key) => return None,
        KeyCode::Down | KeyCode::Char('j') => 1,
        KeyCode::Up | KeyCode::Char('k') => -1,
        KeyCode::PageDown => PAGE,
        KeyCode::PageUp => -PAGE,
        KeyCode::Home | KeyCode::Char('g') => isize::MIN,
        KeyCode::End | KeyCode::Char('G') => isize::MAX,
        _ => return None,
    })
}

impl App {
    pub(crate) fn open_settings(&mut self) {
        let file = self.settings_window.file.as_ref();
        self.settings_window.open = Some(Open::new(file.unwrap_or(&Look::Missing), &self.settings));
    }

    /// The file has this now.
    pub(crate) fn show_settings_of(&mut self, file: &Look) {
        self.settings_window.file = Some(file.clone());
        if let Some(open) = &mut self.settings_window.open {
            open.take(file, &self.settings);
        }
    }

    pub(crate) fn settings_saved(&mut self, saved: Result<Look, String>) {
        match saved {
            Ok(file) => {
                self.take_settings(&file);
            }
            Err(why) => {
                if let Some(open) = &mut self.settings_window.open {
                    open.error = Some(why);
                } else {
                    self.bottom = Bottom::Wrong(format!("{why}."));
                }
            }
        }
    }

    /// Nobody watches here what the switches change. So it is read when the window opens.
    pub(crate) fn settle_switches(&mut self, switches: &Switches) {
        let Some(open) = &mut self.settings_window.open else {
            return;
        };
        if let Some((switch, on)) = open.turns.take() {
            match switches.turn(switch, on) {
                Ok(now) => drop(open.switches.insert(switch, Ok(now))),
                Err(why) => open.error = Some(why),
            }
        } else if open.switches.is_empty() {
            let all = Switch::ALL.into_iter();
            open.switches = all.map(|it| (it, switches.look(it))).collect();
        }
    }

    /// Whether what is typed is a text.
    pub(crate) fn types_in_settings(&self) -> bool {
        let open = self.settings_window.open.as_ref();
        open.is_some_and(|open| open.is_typing)
    }

    pub(crate) fn settings_key(&mut self, key: KeyEvent) {
        let Some(open) = &mut self.settings_window.open else {
            return;
        };
        open.error = None;
        if open.is_typing {
            return open.typed(key);
        }
        if matches!(key.code, KeyCode::Char(char) if !char.is_ascii()) {
            self.bottom = Bottom::Wrong(letter_hint().to_owned());
            return;
        }
        let change = if open.over.is_some() {
            open.key_over(key)
        } else if matches!(key.code, KeyCode::Esc | KeyCode::Char('q')) {
            if open.find.take().is_none() {
                self.settings_window.open = None;
            }
            None
        } else {
            open.key(key)
        };
        self.settings_window.changes.extend(change);
    }

    pub(crate) fn paste_into_settings(&mut self, pasted: &str) {
        if let Some(open) = self.settings_window.open.as_mut().filter(|it| it.is_typing)
            && let Some(field) = &mut open.find
        {
            field.insert(pasted);
        }
    }

    pub(crate) fn scroll_settings(&mut self, steps: isize) {
        if let Some(open) = &mut self.settings_window.open {
            open.step(steps);
        }
    }

    pub(crate) fn show_settings_part(&mut self, part: Part) {
        if let Some(open) = &mut self.settings_window.open {
            (open.over, open.error) = (None, None);
            open.show(part);
        }
    }

    /// A click on a row, or on one of the choices, is the same as `enter` there.
    pub(crate) fn pick_setting(&mut self, at: usize) {
        let Some(open) = &mut self.settings_window.open else {
            return;
        };
        (open.error, open.is_typing) = (None, false);
        let change = if let Some(Over::Choices { at: chosen, .. }) = &mut open.over {
            *chosen = at;
            open.agree()
        } else {
            open.at = at;
            open.go_on()
        };
        self.settings_window.changes.extend(change);
    }
}

pub(crate) fn title() -> &'static str {
    say!("Settings", as "of nook")
}

#[cfg(test)]
mod tests;
