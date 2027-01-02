//! What a person chooses for the terminal UI and the app, from `~/.nook/ui.toml` on the machine
//! where they are open. The daemon uses none of it. `docs/terminal-ui/settings.md` has the format.

mod auto_merge;
mod change;
mod edit;
mod file;
mod keys;
mod rows;
mod switch;

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use nook_words::{Language, say};
use toml::de::{DeTable, DeValue};

pub use change::{Change, Differs, What};
pub use file::{look, watch};
use keys::Found;
pub use keys::{Code, Key, KeyAction, KeyName, Keys, Screen, Sequence, Window, keys_of_the_app};
pub use rows::{Part, Pressed, Row, Settings};
pub use switch::{Switch, Switches, Turned};

pub const UI_FILE: &str = "~/.nook/ui.toml";

/// Which of the two reads the file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Interface {
    Terminal,
    /// The one for the Mac.
    App,
}

impl Interface {
    #[must_use]
    pub fn other(self) -> Self {
        match self {
            Self::Terminal => Self::App,
            Self::App => Self::Terminal,
        }
    }

    /// What its own tables are in.
    fn table(self) -> &'static str {
        match self {
            Self::Terminal => "tui",
            Self::App => "gui",
        }
    }
}

/// For whom a line of the file is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum For {
    Both,
    /// Here it wins.
    Only(Interface),
}

/// Each is on until somebody turns it off, and what the system has too is as there.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Setting {
    Desktop,
    Sound,
    /// Without it, nothing is selected with the mouse, and the clipboard is never written, also not
    /// for an agent.
    Copy,
    Motion,
    Hints,
    Language,
    /// Only the app has colors of its own.
    Appearance,
    /// Whether the app is in the menu bar also without a window.
    MenuBar,
}

impl Setting {
    pub const ALL: [Self; 8] = [
        Self::Desktop,
        Self::Sound,
        Self::Copy,
        Self::Motion,
        Self::Hints,
        Self::Language,
        Self::Appearance,
        Self::MenuBar,
    ];

    #[must_use]
    pub fn name(self) -> (&'static str, &'static str) {
        match self {
            Self::Desktop => ("notify", "desktop"),
            Self::Sound => ("notify", "sound"),
            Self::Copy => ("clipboard", "copy"),
            Self::Motion => ("screen", "motion"),
            Self::Hints => ("screen", "hints"),
            Self::Language => ("screen", "language"),
            Self::Appearance => ("screen", "appearance"),
            Self::MenuBar => ("menu_bar", "keep"),
        }
    }

    fn default(self) -> Used {
        let value = match self {
            Self::Language => Value::Language(None),
            Self::Appearance => Value::Appearance(Appearance::System),
            _ => Value::On(true),
        };
        Used {
            value,
            source: Source::Default,
        }
    }

    /// What it can be besides [`Value::On`], in the order of a screen. Empty if it is that.
    fn words(self) -> Vec<Value> {
        let languages = Language::ALL.into_iter().map(Some);
        match self {
            Self::Language => {
                let all = std::iter::once(None).chain(languages);
                all.map(Value::Language).collect()
            }
            Self::Appearance => Appearance::ALL.map(Value::Appearance).to_vec(),
            _ => Vec::new(),
        }
    }

    fn read(self, value: &DeValue<'_>) -> Result<Value, String> {
        let found = value.type_str();
        let known = self.words();
        if known.is_empty() {
            let expected = || say!("expected a boolean, found {found}", found);
            return value.as_bool().map(Value::On).ok_or_else(expected);
        }
        let Some(word) = value.as_str() else {
            return Err(say!("expected a string, found {found}", found));
        };
        let words: Vec<_> = known.iter().map(|it| it.word()).collect();
        let known = known.iter().find(|it| it.word() == word);
        known.copied().ok_or_else(|| unknown(&words))
    }
}

impl fmt::Display for Setting {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (table, key) = self.name();
        write!(f, "{table}.{key}")
    }
}

const OF_SYSTEM: &str = "system";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Appearance {
    System,
    Light,
    Dark,
}

impl Appearance {
    pub const ALL: [Self; 3] = [Self::System, Self::Light, Self::Dark];
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Value {
    On(bool),
    /// `None` is that of the system.
    Language(Option<Language>),
    Appearance(Appearance),
}

impl Value {
    fn word(self) -> &'static str {
        match self {
            Self::On(true) => "true",
            Self::On(false) => "false",
            Self::Language(language) => language.map_or(OF_SYSTEM, Language::tag),
            Self::Appearance(Appearance::System) => OF_SYSTEM,
            Self::Appearance(Appearance::Light) => "light",
            Self::Appearance(Appearance::Dark) => "dark",
        }
    }
}

/// As the file has it.
impl fmt::Display for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::On(_) => f.write_str(self.word()),
            _ => write!(f, "\"{}\"", self.word()),
        }
    }
}

const TABLES: [&str; 4] = ["notify", "clipboard", "screen", "menu_bar"];
const ALL_TABLES: [&str; 7] = [
    "notify",
    "clipboard",
    "screen",
    "menu_bar",
    "keys",
    "tui",
    "gui",
];
const TABLES_FOR_ONE: [&str; 5] = ["notify", "clipboard", "screen", "menu_bar", "keys"];

/// What is left out of the file, or why all of it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    line: Option<usize>,
    what: String,
}

impl Problem {
    fn on_line(line: usize, what: impl Into<String>) -> Self {
        Self {
            line: Some(line),
            what: what.into(),
        }
    }

    /// A sentence that names the file.
    fn of_the_file(what: String) -> Self {
        Self { line: None, what }
    }
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.line {
            Some(line) => f.write_str(&say!(
                "{file}, line {line}: {what}",
                file = UI_FILE,
                line,
                what = self.what,
            )),
            None => f.write_str(&self.what),
        }
    }
}

fn line_of(text: &[u8], offset: usize) -> usize {
    let before = text.iter().take(offset);
    before.filter(|&&byte| byte == b'\n').count() + 1
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Look {
    Missing,
    Unreadable(Problem),
    Text(String),
}

#[derive(Debug, Default)]
struct Written {
    /// For both.
    chosen: BTreeMap<Setting, Used>,
    /// For only the one that reads, where these win.
    own: BTreeMap<Setting, Used>,
    /// In the order of the file.
    problems: Vec<Problem>,
    /// Whether a problem can be about a [`Setting`]. The keys have tables of their own.
    has_mistake: bool,
    /// Whether one of them can be about a line for only the one that reads.
    has_own_mistake: bool,
    keys: Keys,
}

/// A line that is wrong is left out, and the others count.
fn read(text: &str, own: Interface) -> Result<Written, Problem> {
    let line = |at| line_of(text.as_bytes(), at);
    let root = DeTable::parse(text).map_err(|error| match error.span() {
        Some(span) => Problem::on_line(line(span.start), error.message()),
        None => Problem::of_the_file(format!("{UI_FILE}: {}", error.message())),
    })?;
    let mut reader = Reader {
        own,
        text: text.as_bytes(),
        written: Written::default(),
        problems: Vec::new(),
        keys: Found::default(),
    };
    for (name, value) in root.get_ref() {
        let (at, name) = (name.span().start, name.get_ref());
        match name.as_ref() {
            "tui" => reader.tables_for_one(Interface::Terminal, at, value.get_ref()),
            "gui" => reader.tables_for_one(Interface::App, at, value.get_ref()),
            _ => reader.table(For::Both, (name, name), at, value.get_ref(), &ALL_TABLES),
        }
    }
    let Reader {
        mut written,
        mut problems,
        mut keys,
        ..
    } = reader;
    written.keys = keys.settle(own, line);
    problems.append(&mut keys.problems);
    problems.sort();
    let problems = problems.into_iter();
    written.problems = problems
        .map(|(at, what)| Problem::on_line(line(at), what))
        .collect();
    Ok(written)
}

struct Reader<'a> {
    own: Interface,
    text: &'a [u8],
    written: Written,
    /// Each with its place in the text.
    problems: Vec<(usize, String)>,
    keys: Found,
}

impl Reader<'_> {
    fn wrong(&mut self, of: For, at: usize, what: String) {
        self.written.has_mistake |= of != For::Only(self.own.other());
        self.written.has_own_mistake |= of == For::Only(self.own);
        self.problems.push((at, what));
    }

    fn tables_for_one(&mut self, only: Interface, at: usize, value: &DeValue<'_>) {
        let (of, name) = (For::Only(only), only.table());
        let Some(tables) = value.as_table() else {
            let found = value.type_str();
            self.wrong(of, at, format!("{name}: {}", no_table(found)));
            return;
        };
        for (table, value) in tables {
            let (at, table) = (table.span().start, table.get_ref());
            let full = format!("{name}.{table}");
            self.table(of, (table, &full), at, value.get_ref(), &TABLES_FOR_ONE);
        }
    }

    /// `full` is its name in the file, and `known` what can be in it.
    fn table(
        &mut self,
        of: For,
        (name, full): (&str, &str),
        at: usize,
        value: &DeValue<'_>,
        known: &[&str],
    ) {
        if name == "keys" {
            return self.keys.add(of, full, at, value);
        }
        let Some(table) = TABLES.into_iter().find(|table| *table == name) else {
            // The name can be a wrong one of an own table.
            self.written.has_own_mistake |= of == For::Both;
            return self.wrong(of, at, format!("{full}: {}", unknown(known)));
        };
        let known = Setting::ALL.into_iter().filter(|it| it.name().0 == table);
        let Some(entries) = value.as_table() else {
            let found = value.type_str();
            self.wrong(of, at, format!("{full}: {}", no_table(found)));
            return;
        };
        for (key, value) in entries {
            let (at, key) = (key.span().start, key.get_ref());
            let Some(setting) = known.clone().find(|it| it.name().1 == key.as_ref()) else {
                let known: Vec<_> = known.clone().map(|it| it.name().1).collect();
                self.wrong(of, at, format!("{full}.{key}: {}", unknown(&known)));
                continue;
            };
            let value = match setting.read(value.get_ref()) {
                Ok(value) => value,
                Err(why) => {
                    self.wrong(of, at, format!("{full}.{key}: {why}"));
                    continue;
                }
            };
            let used = Used {
                value,
                source: Source::File(line_of(self.text, at)),
            };
            match of {
                For::Both => self.written.chosen.insert(setting, used),
                For::Only(only) if only == self.own => self.written.own.insert(setting, used),
                For::Only(_) => None,
            };
        }
    }
}

fn unknown(known: &[&str]) -> String {
    say!(
        "unknown name, expected one of: {names}",
        names = known.join(", ")
    )
}

fn no_table(found: &str) -> String {
    say!("expected a table, found {found}", found)
}

/// What either of the two says about it, in the order of the file.
#[must_use]
pub fn check(text: &str) -> Vec<Problem> {
    let says = |own| read(text, own).map_or_else(|problem| vec![problem], |it| it.problems);
    let mut all = says(Interface::Terminal);
    let of_the_app = says(Interface::App);
    let new = of_the_app.into_iter().filter(|it| !all.contains(it));
    let new: Vec<_> = new.collect();
    all.extend(new);
    all.sort_by_key(|problem| problem.line);
    all
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Default,
    /// This line of `ui.toml`.
    File(usize),
}

impl fmt::Display for Source {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Default => f.write_str("the default"),
            Self::File(line) => write!(f, "{UI_FILE}, line {line}"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Used {
    pub value: Value,
    pub source: Source,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Said {
    pub took: Vec<(Setting, Value)>,
    pub took_keys: Vec<(KeyName, String)>,
    /// Each without a full stop.
    pub wrong: Vec<String>,
    pub is_right_again: bool,
}

impl Said {
    /// For when nobody has heard this before `next` came.
    #[must_use]
    pub fn and_then(mut self, next: Self) -> Self {
        let is_old =
            |(setting, _): &(Setting, Value)| next.took.iter().any(|(it, _)| it == setting);
        self.took.retain(|it| !is_old(it));
        self.took.extend(next.took);
        let is_old = |(name, _): &(KeyName, String)| {
            let mut new = next.took_keys.iter();
            new.any(|(it, _)| it == name)
        };
        self.took_keys.retain(|it| !is_old(it));
        self.took_keys.extend(next.took_keys);
        self.wrong = next.wrong;
        self.is_right_again |= next.is_right_again;
        self
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InUse {
    interface: Interface,
    /// In the order of [`Setting::ALL`].
    used: [Used; Setting::ALL.len()],
    /// Those whose line is for only this interface.
    own: BTreeSet<Setting>,
    keys: Keys,
    is_wrong: bool,
}

impl InUse {
    /// Without a file.
    #[must_use]
    pub fn new(interface: Interface) -> Self {
        Self {
            interface,
            used: Setting::ALL.map(Setting::default),
            own: BTreeSet::new(),
            keys: Keys::default(),
            is_wrong: false,
        }
    }

    #[must_use]
    pub fn begin(look: &Look, interface: Interface) -> (Self, Vec<String>) {
        let mut this = Self::new(interface);
        let written = match look {
            Look::Missing => Ok(Written::default()),
            Look::Unreadable(problem) => Err(problem.clone()),
            Look::Text(text) => read(text, interface),
        };
        let written = written.unwrap_or_else(|problem| Written {
            problems: vec![problem],
            ..Written::default()
        });
        let wrong = this.apply(&written).wrong;
        (this, wrong)
    }

    /// If nothing in the file can be used, because it is gone, empty, or not TOML, every setting
    /// stays as it is in use. While the file has a mistake, so does each that has no line in it,
    /// because its name may be the mistake.
    pub fn change(&mut self, look: &Look) -> Said {
        let problem = match look {
            Look::Text(text) if !text.trim().is_empty() => match read(text, self.interface) {
                Ok(written) => return self.apply(&written),
                Err(problem) => problem,
            },
            Look::Unreadable(problem) => problem.clone(),
            // Nothing in use is from the file, so nobody misses it.
            _ if !self.uses_the_file() => return Said::default(),
            Look::Text(_) => Problem::of_the_file(say!("{file} is empty", file = UI_FILE)),
            Look::Missing => Problem::of_the_file(say!("{file} is gone", file = UI_FILE)),
        };
        self.is_wrong = true;
        Said {
            wrong: vec![say!("{problem}. The settings in use stay", problem)],
            ..Said::default()
        }
    }

    fn of_the_file(&self) -> impl Iterator<Item = (Setting, Value, For)> {
        let all = self.all();
        let all = all.filter(|(_, used)| matches!(used.source, Source::File(_)));
        all.map(|(setting, used)| {
            let is_own = self.own.contains(&setting);
            let of = if is_own {
                For::Only(self.interface)
            } else {
                For::Both
            };
            (setting, used.value, of)
        })
    }

    fn uses_the_file(&self) -> bool {
        let mut used = self.used.iter();
        self.keys.use_the_file() || used.any(|used| matches!(used.source, Source::File(_)))
    }

    fn apply(&mut self, written: &Written) -> Said {
        let wrong: Vec<_> = written.problems.iter().map(ToString::to_string).collect();
        let mut took = Vec::new();
        for (setting, used) in Setting::ALL.into_iter().zip(&mut self.used) {
            let own = written.own.get(&setting);
            // Its own line may be the one with the mistake.
            let stays = own.is_none() && written.has_own_mistake && self.own.contains(&setting);
            let now = if stays {
                *used
            } else if let Some(&now) = own.or_else(|| written.chosen.get(&setting)) {
                now
            } else if written.has_mistake && used.source != Source::Default {
                *used
            } else {
                setting.default()
            };
            if now.value != used.value {
                took.push((setting, now.value));
            }
            *used = now;
            if own.is_some() {
                self.own.insert(setting);
            } else if !stays {
                self.own.remove(&setting);
            }
        }
        // A wrong line gives an action its default back at once: beside the other lines, a key from
        // before could be that of something else.
        let took_keys = self.keys.changed(&written.keys);
        self.keys = written.keys.clone();
        let was_wrong = std::mem::replace(&mut self.is_wrong, !written.problems.is_empty());
        Said {
            is_right_again: was_wrong && wrong.is_empty(),
            took,
            took_keys,
            wrong,
        }
    }

    #[must_use]
    pub fn keys(&self) -> &Keys {
        &self.keys
    }

    #[must_use]
    pub fn value(&self, setting: Setting) -> Value {
        self.used[setting as usize].value
    }

    #[must_use]
    pub fn is_on(&self, setting: Setting) -> bool {
        self.value(setting) == Value::On(true)
    }

    /// `None` is that of the system, which the terminal and the app find out in their own ways.
    #[must_use]
    pub fn language(&self) -> Option<Language> {
        match self.value(Setting::Language) {
            Value::Language(language) => language,
            _ => None,
        }
    }

    #[must_use]
    pub fn appearance(&self) -> Appearance {
        match self.value(Setting::Appearance) {
            Value::Appearance(appearance) => appearance,
            _ => Appearance::System,
        }
    }

    pub fn all(&self) -> impl Iterator<Item = (Setting, Used)> {
        Setting::ALL.into_iter().zip(self.used)
    }
}

#[cfg(test)]
mod tests;
