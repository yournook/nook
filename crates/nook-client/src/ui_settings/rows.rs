//! The screen for the settings, as far as it is the same in the terminal UI and the app. Each of
//! them only draws it.

use std::time::Duration;

use nook_protocol::paths::NookDir;
use nook_words::{say, sentence};

use super::change::{Change, Differs, Text, What, preview};
use super::file::{LOCK_WAIT, write};
use super::keys::{
    Key, KeyAction, KeyName, Reader, Screen, Sequence, Window, can_have, says_fixed, usable,
};
use super::{Appearance, For, InUse, Interface, Look, Setting, Value};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    General,
    Notifications,
    Copying,
    Keys,
}

impl Part {
    pub const ALL: [Self; 4] = [
        Self::General,
        Self::Notifications,
        Self::Copying,
        Self::Keys,
    ];

    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::General => say!("General"),
            Self::Notifications => say!("Notifications"),
            Self::Copying => say!("Copying"),
            Self::Keys => say!("Keys"),
        }
    }

    /// `of` is whose screen it is. The colors of a terminal are those of the terminal, and the app
    /// has no row of keys.
    fn settings(self, of: Interface) -> Vec<Setting> {
        use Setting::{Appearance, Copy, Desktop, Hints, Language, MenuBar, Motion, Sound};
        match (self, of) {
            (Self::General, Interface::App) => vec![Language, Appearance, MenuBar, Motion],
            (Self::General, Interface::Terminal) => vec![Language, Appearance, Motion, Hints],
            (Self::Notifications, _) => vec![Desktop, Sound],
            (Self::Copying, _) => vec![Copy],
            (Self::Keys, _) => Vec::new(),
        }
    }
}

/// One setting, or the keys of one action.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub what: What,
    pub name: String,
    pub value: String,
    /// Nobody can change it here, and `about` says why.
    pub is_fixed: bool,
    /// What it does, or where it counts.
    pub about: Option<String>,
    /// That the other one has another value, and which.
    pub other: Option<String>,
    /// A change of it holds for only this one.
    pub is_only_here: bool,
    /// Keys as nook has them without the file.
    pub is_default: bool,
}

impl Row {
    /// The terminal and the app.
    #[must_use]
    pub fn is_for_both(&self) -> bool {
        self.what.is_for_both()
    }

    /// The other one has another value, or can have one after the next change.
    #[must_use]
    pub fn is_apart(&self) -> bool {
        self.is_only_here || self.other.is_some()
    }

    /// Takes it apart from the other one, or brings both together again. `None` if only this one has
    /// it.
    #[must_use]
    pub fn for_one_or_both(&self) -> Option<Change> {
        self.is_for_both().then(|| {
            if self.is_apart() {
                Change::UseTheSame(self.what)
            } else {
                Change::OnlyHere(self.what)
            }
        })
    }
}

/// What a person gets who presses a key for an action.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Pressed {
    Free(Change),
    /// `says` names what has the key. The change takes it from there.
    Taken {
        says: String,
        change: Change,
    },
    /// Why it cannot be.
    Not(String),
}

/// What both of them have now, seen from one of them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    of: Interface,
    text: Text,
    here: InUse,
    there: InUse,
    wrong: Vec<String>,
}

impl What {
    /// As a person reads it.
    pub(super) fn shown(self, settings: &InUse) -> String {
        match self {
            Self::Setting(setting) => settings.value(setting).shown().to_owned(),
            Self::Keys(name) => shown(settings.keys().of_name(name)),
        }
    }

    /// Below the heading of its part, or of its window.
    #[must_use]
    pub fn name(self) -> String {
        match self {
            Self::Setting(setting) => setting.title().to_owned(),
            Self::Keys(name) => sentence(name.action.label()),
        }
    }

    /// Whether it does anything there.
    pub(super) fn is_for(self, interface: Interface) -> bool {
        match self {
            Self::Setting(setting) => setting.is_for(interface),
            Self::Keys(name) => name.action.is_for(interface),
        }
    }

    pub(super) fn is_for_both(self) -> bool {
        self.is_for(Interface::Terminal) && self.is_for(Interface::App)
    }

    /// Where nothing else says of which window it is.
    pub(super) fn whole_name(self) -> String {
        match self {
            Self::Setting(_) => self.name(),
            Self::Keys(name) => sentence(&in_window(name)),
        }
    }
}

fn in_window(name: KeyName) -> String {
    let action = name.action.label();
    if name.is_home() {
        return action.to_owned();
    }
    say!(
        "{what} {place}", as "what is so, and where",
        what = action,
        place = name.window,
    )
}

fn shown(keys: &[Sequence]) -> String {
    if keys.is_empty() {
        return say!("No key").to_owned();
    }
    let keys: Vec<_> = keys.iter().map(ToString::to_string).collect();
    keys.join(", ")
}

impl Value {
    /// A language is in its own words, so that whoever chose a wrong one finds the way back.
    #[must_use]
    pub fn shown(self) -> &'static str {
        match self {
            Self::On(true) => say!("On"),
            Self::On(false) => say!("Off"),
            Self::Language(Some(language)) => language.name(),
            Self::Language(None) | Self::Appearance(Appearance::System) => {
                say!("Follow the system")
            }
            Self::Appearance(Appearance::Light) => say!("Light"),
            Self::Appearance(Appearance::Dark) => say!("Dark"),
        }
    }
}

impl Setting {
    fn title(self) -> &'static str {
        match self {
            Self::Desktop => say!("On the desktop"),
            Self::Sound => say!("Sound"),
            Self::Copy => say!("Copy what the mouse selects"),
            Self::Motion => say!("Moving marks"),
            Self::Hints => say!("The row of keys"),
            Self::Language => say!("Language"),
            Self::Appearance => say!("Appearance"),
            Self::MenuBar => say!("Stay in the menu bar"),
        }
    }

    fn about(self, of: Interface) -> Option<&'static str> {
        Some(match self {
            Self::Desktop => say!("A notification when a task needs you"),
            Self::Sound => say!("A sound when a task needs you"),
            // There, cmd+c copies what the person selects, whatever this is.
            Self::Copy if of == Interface::App => {
                say!("The terminal of an agent copies what you select in it with the mouse")
            }
            Self::Copy => {
                say!("Without it, nook never writes the clipboard, also not for an agent")
            }
            Self::Motion => say!("The mark of what works turns"),
            Self::Hints => say!("The last row names the keys"),
            Self::MenuBar => say!("The app goes on there when its window is closed"),
            Self::Language | Self::Appearance => return None,
        })
    }

    /// What a person chooses from.
    #[must_use]
    pub fn choices(self) -> Vec<Value> {
        let words = self.words();
        if words.is_empty() {
            vec![Value::On(true), Value::On(false)]
        } else {
            words
        }
    }

    fn is_for(self, interface: Interface) -> bool {
        match interface {
            Interface::Terminal => !matches!(self, Self::Appearance | Self::MenuBar),
            Interface::App => self != Self::Hints,
        }
    }
}

impl Interface {
    /// For a heading of its value.
    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Terminal => say!("Terminal"),
            Self::App => say!("App"),
        }
    }

    /// At the top of the screen.
    #[must_use]
    pub fn hold_for_both() -> &'static str {
        say!("These settings hold for the app and the terminal.")
    }

    #[must_use]
    pub fn only_here(self) -> &'static str {
        match self {
            Self::Terminal => say!("Only in the terminal"),
            Self::App => say!("Only in the app"),
        }
    }

    /// Gives the other one the value of this one.
    #[must_use]
    pub fn use_the_same(self) -> &'static str {
        match self {
            Self::Terminal => say!("Use the same in the app"),
            Self::App => say!("Use the same in the terminal"),
        }
    }

    #[must_use]
    pub fn take_over(self) -> &'static str {
        match self {
            Self::Terminal => say!("Take over from the app"),
            Self::App => say!("Take over from the terminal"),
        }
    }
}

impl Window {
    /// Above its keys.
    #[must_use]
    pub fn heading(self) -> String {
        match self {
            // What only the board has is there too.
            Self::Board => say!("On the board and in all windows").to_owned(),
            window => sentence(&window.to_string()),
        }
    }
}

impl Settings {
    /// `in_use` is of the one that shows them. It can have more than the file says, because what was
    /// in use before a file that is gone or broken goes on.
    #[must_use]
    pub fn new(look: &Look, in_use: &InUse) -> Self {
        let of = in_use.interface;
        let mut here = in_use.clone();
        let wrong = here.change(look).wrong;
        let text = match look {
            Look::Text(text) => text,
            Look::Missing | Look::Unreadable(_) => "",
        };
        let text = Text::with_in_use(text, in_use);
        let there = match text.other() {
            Some(there) if !matches!(look, Look::Unreadable(_)) => there,
            // Nobody knows what the other one goes on with.
            _ => here.clone(),
        };
        Self {
            of,
            text,
            here,
            there,
            wrong,
        }
    }

    #[must_use]
    pub fn interface(&self) -> Interface {
        self.of
    }

    #[must_use]
    pub fn in_use(&self) -> &InUse {
        &self.here
    }

    /// What is wrong in the file, with the line. It comes first on the screen.
    #[must_use]
    pub fn wrong(&self) -> &[String] {
        &self.wrong
    }

    /// The keys are in the order of their windows.
    #[must_use]
    pub fn rows(&self, part: Part) -> Vec<Row> {
        if part != Part::Keys {
            let settings = part.settings(self.of).into_iter();
            return settings.map(|it| self.row(What::Setting(it))).collect();
        }
        let names = self.here.keys().all().map(|it| it.0);
        let names: Vec<_> = names.filter(|it| it.action.is_for(self.of)).collect();
        let of = |window| { names.iter() }.filter(move |name| name.window == window);
        { Window::ALL.into_iter().flat_map(of) }
            .map(|name| self.row(What::Keys(*name)))
            .collect()
    }

    /// The rows of the keys whose name or key has `text`.
    #[must_use]
    pub fn find(&self, text: &str) -> Vec<Row> {
        let wanted = text.trim();
        let mut rows = self.rows(Part::Keys);
        rows.retain(|row| {
            let name = row.name.to_lowercase();
            // `a` and `A` are two keys.
            name.contains(&wanted.to_lowercase()) || row.value.split(", ").any(|key| key == wanted)
        });
        rows
    }

    #[must_use]
    pub fn row(&self, what: What) -> Row {
        let (value, there) = (what.shown(&self.here), what.shown(&self.there));
        let is_fixed = !what.is_for(self.of);
        let is_for_both = what.is_for_both();
        let other = (is_for_both && value != there).then(|| {
            say!(
                "{name}: {value}",
                name = self.of.other().name(),
                value = there
            )
        });
        let is_only_here = self.text.has_line(For::Only(self.of), what);
        let about = match what {
            _ if is_fixed => Some(say!("The terminal has its own colors").to_owned()),
            What::Setting(setting) => setting.about(self.of).map(str::to_owned),
            // The heading says it only for its window.
            What::Keys(_) => None,
        };
        Row {
            what,
            name: what.name(),
            value: if is_fixed {
                say!("As the terminal").to_owned()
            } else {
                value
            },
            is_fixed,
            about,
            other,
            is_only_here,
            is_default: match what {
                What::Setting(setting) => self.here.value(setting) == setting.default().value,
                What::Keys(name) => {
                    let keys = self.here.keys();
                    keys.of_name(name) == name.default_in(keys)
                }
            },
        }
    }

    /// Turns what is on or off into the other one.
    #[must_use]
    pub fn turned(&self, setting: Setting) -> Option<Change> {
        match self.here.value(setting) {
            Value::On(is_on) => Some(Change::Set(setting, Value::On(!is_on))),
            _ => None,
        }
    }

    /// Whether `key` is only the first of two keys for `name`, because what says whom to talk to
    /// or where to open a terminal begins with it there.
    #[must_use]
    pub fn needs_second(&self, name: KeyName, key: Key) -> bool {
        let can_follow = name.window == Window::Board && name.action.windows() == [Window::Board];
        let mut asking = KeyAction::ALL.iter().filter(|it| it.asks(Screen::Board));
        let keys = self.here.keys();
        can_follow && asking.any(|&it| keys.of_name(it.into()).contains(&key.into()))
    }

    /// For `name`, in the place of its keys, or `also` beside them.
    #[must_use]
    pub fn press(&self, name: KeyName, key: Sequence, also: bool) -> Pressed {
        let mut keys = Vec::new();
        if also {
            keys.extend_from_slice(self.here.keys().of_name(name));
        }
        if !keys.contains(&key) {
            keys.push(key);
        }
        self.give(name, keys, None)
    }

    #[must_use]
    pub fn to_default(&self, name: KeyName) -> Pressed {
        let keys = name.default_in(self.here.keys());
        self.give(name, keys, Some(Change::ToDefault(name)))
    }

    /// `simply` is how to change it if nothing else has one of the keys.
    fn give(&self, name: KeyName, keys: Vec<Sequence>, simply: Option<Change>) -> Pressed {
        let of = self.text.place_of(What::Keys(name));
        let reader = Reader::of(of);
        if let Err(why) =
            usable(&keys, reader).and_then(|()| can_have(name.window, name.action, &keys))
        {
            return Pressed::Not(sentence(&why));
        }
        let fixed = { keys.iter() }.find_map(|key| Some((*key, name.is_fixed(*key)?)));
        if let Some((key, screen)) = fixed {
            return Pressed::Not(sentence(&says_fixed(key, screen)));
        }
        let from = name.taken_from(&keys, self.here.keys());
        let besides = match self.of {
            Interface::App => name.besides(&keys, self.here.keys()),
            Interface::Terminal => Vec::new(),
        };
        let change = Change::Keys {
            name,
            keys,
            from: from.clone(),
        };
        let change = match simply {
            Some(simply) if from.is_empty() => simply,
            _ => change,
        };
        if from.is_empty() && besides.is_empty() {
            return Pressed::Free(change);
        }
        let by = from.into_iter().map(in_window);
        let by = by.chain(besides.into_iter().map(str::to_owned));
        let says = say!("It is the key for: {names}", names = nook_words::list(by));
        Pressed::Taken { says, change }
    }

    /// What `change` does, before anybody agrees to it. An error says why it cannot be.
    pub fn preview(&self, change: &Change) -> Result<Vec<Differs>, String> {
        preview(&self.text, change)
    }

    /// Above what [`Self::preview`] gives.
    #[must_use]
    pub fn says_before(&self, change: &Change, differs: &[Differs]) -> &'static str {
        match (change, differs) {
            (Change::TakeOver, []) => say!("The app and the terminal have the same settings."),
            (_, []) => say!("Every key is at its default."),
            (Change::AllKeysToDefault, _) if self.text.has_keys_for_both() => {
                say!("This changes in the app and in the terminal:")
            }
            _ => say!("This changes here:"),
        }
    }

    /// Writes what an older app kept in files of its own, for only the app if the terminal has it
    /// too. What has a line stays as it is, also if that is wrong. It waits for a second at most.
    pub fn take_kept(nook: &NookDir, kept: &[(Setting, Value)]) -> Result<Look, String> {
        write(nook, Duration::from_secs(1), |text| {
            Text::new(text, Interface::App).with_kept(kept)
        })
    }

    /// Writes only what `change` is about, also if the file has changed since it was read. An error
    /// says what to do, and then nothing is written.
    pub fn save(nook: &NookDir, in_use: &InUse, change: &Change) -> Result<Look, String> {
        write(nook, LOCK_WAIT, |text| {
            Text::with_in_use(text, in_use).after(change)
        })
    }
}

#[cfg(test)]
mod tests;
