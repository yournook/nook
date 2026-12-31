//! What a person chooses for the screen, from the file `~/.nook/ui.toml` on the machine where
//! the screen is open. `docs/terminal-ui/settings.md` has its format.
//! The daemon uses none of them.

mod keys;

use std::collections::{BTreeMap, BTreeSet};
use std::{fmt, fs, io};

use nook_protocol::paths::NookDir;
use toml::de::{DeTable, DeValue};

pub use keys::{Code, Key, KeyAction, KeyName, Keys, Screen, Sequence, Window};
use keys::{Found, Of};

/// How a person reads the path of the file.
pub const UI_FILE: &str = "~/.nook/ui.toml";

/// One setting. Each is on until somebody turns it off.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Setting {
    /// Whether a task that needs the user sends a desktop notification.
    Desktop,
    /// Whether it rings the bell of the terminal.
    Sound,
    /// Whether text that is selected with the mouse is copied. Without it, nothing is
    /// selected, and the clipboard is never written, also not for an agent.
    Copy,
    /// Whether the mark of what nook runs turns. Without it, the mark stands still.
    Motion,
    /// Whether the last row of the screen lists keys.
    Hints,
}

impl Setting {
    pub const ALL: [Self; 5] = [
        Self::Desktop,
        Self::Sound,
        Self::Copy,
        Self::Motion,
        Self::Hints,
    ];

    /// Its table and its key.
    #[must_use]
    pub fn name(self) -> (&'static str, &'static str) {
        match self {
            Self::Desktop => ("notify", "desktop"),
            Self::Sound => ("notify", "sound"),
            Self::Copy => ("clipboard", "copy"),
            Self::Motion => ("screen", "motion"),
            Self::Hints => ("screen", "hints"),
        }
    }
}

impl fmt::Display for Setting {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (table, key) = self.name();
        write!(f, "{table}.{key}")
    }
}

/// The tables with a [`Setting`].
const TABLES: [&str; 3] = ["notify", "clipboard", "screen"];
/// The tables of the file, and those that `tui` and `gui` can have.
const ALL_TABLES: [&str; 6] = ["notify", "clipboard", "screen", "keys", "tui", "gui"];
const TABLES_FOR_ONE: [&str; 4] = ["notify", "clipboard", "screen", "keys"];

/// Something in the file that is left out, or why all of it is.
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

    fn of_the_file(what: impl Into<String>) -> Self {
        Self {
            line: None,
            what: what.into(),
        }
    }
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.line {
            Some(line) => write!(f, "{UI_FILE}, line {line}: {}", self.what),
            None => write!(f, "{UI_FILE} {}", self.what),
        }
    }
}

/// The number of the line with the byte at `offset`.
fn line_of(text: &[u8], offset: usize) -> usize {
    let before = text.iter().take(offset);
    before.filter(|&&byte| byte == b'\n').count() + 1
}

/// What is at the place of the file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Look {
    Missing,
    Unreadable(Problem),
    Text(String),
}

/// Looks at the file. A link that leads nowhere is not missing, because somebody made it.
#[must_use]
pub fn look(nook: &NookDir) -> Look {
    let path = nook.ui_file();
    let bytes = match fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound && !path.is_symlink() => {
            return Look::Missing;
        }
        Err(error) => {
            return Look::Unreadable(Problem::of_the_file(format!("cannot be read: {error}")));
        }
    };
    String::from_utf8(bytes).map_or_else(
        |error| {
            let line = line_of(error.as_bytes(), error.utf8_error().valid_up_to());
            Look::Unreadable(Problem::on_line(line, "the text is not valid UTF-8"))
        },
        Look::Text,
    )
}

/// What the text of a file says about the settings.
#[derive(Debug, Default)]
struct Written {
    /// For both interfaces.
    chosen: BTreeMap<Setting, Used>,
    /// For only the terminal UI, where these win.
    own: BTreeMap<Setting, Used>,
    /// What is left out, in the order of the file.
    problems: Vec<Problem>,
    /// Whether a problem can be about a [`Setting`]. The keys have tables of their own.
    has_mistake: bool,
    /// Whether one of them can be about a line for only the terminal UI.
    has_own_mistake: bool,
    keys: Keys,
}

/// Reads `text`. A line that is wrong is left out, and the others count.
///
/// # Errors
///
/// Fails if the text is not TOML.
fn read(text: &str) -> Result<Written, Problem> {
    let line = |at| line_of(text.as_bytes(), at);
    let root = DeTable::parse(text).map_err(|error| Problem {
        line: error.span().map(|span| line(span.start)),
        what: error.message().to_owned(),
    })?;
    let mut reader = Reader {
        text: text.as_bytes(),
        written: Written::default(),
        problems: Vec::new(),
        keys: Found::default(),
    };
    for (name, value) in root.get_ref() {
        let (at, name) = (name.span().start, name.get_ref());
        match name.as_ref() {
            "tui" => reader.tables_for_one(Of::Tui, name, at, value.get_ref()),
            "gui" => reader.tables_for_one(Of::Gui, name, at, value.get_ref()),
            _ => reader.table(Of::Both, (name, name), at, value.get_ref(), &ALL_TABLES),
        }
    }
    let Reader {
        mut written,
        mut problems,
        mut keys,
        ..
    } = reader;
    written.keys = keys.settle(line);
    problems.append(&mut keys.problems);
    problems.sort();
    let problems = problems.into_iter();
    written.problems = problems
        .map(|(at, what)| Problem::on_line(line(at), what))
        .collect();
    Ok(written)
}

struct Reader<'a> {
    text: &'a [u8],
    written: Written,
    /// Each with its place in the text.
    problems: Vec<(usize, String)>,
    keys: Found,
}

impl Reader<'_> {
    /// Notes what is wrong at `at` in a table for `of`.
    fn wrong(&mut self, of: Of, at: usize, what: String) {
        self.written.has_mistake |= of != Of::Gui;
        self.written.has_own_mistake |= of == Of::Tui;
        self.problems.push((at, what));
    }

    /// Takes in the table `name`, which is for only the terminal UI or only the GUI.
    fn tables_for_one(&mut self, of: Of, name: &str, at: usize, value: &DeValue<'_>) {
        let Some(tables) = value.as_table() else {
            let found = value.type_str();
            self.wrong(of, at, format!("{name}: expected a table, found {found}"));
            return;
        };
        for (table, value) in tables {
            let (at, table) = (table.span().start, table.get_ref());
            let full = format!("{name}.{table}");
            self.table(of, (table, &full), at, value.get_ref(), &TABLES_FOR_ONE);
        }
    }

    /// Takes in a table, whose name in the file is `full`. Which there can be is `known`.
    fn table(
        &mut self,
        of: Of,
        (name, full): (&str, &str),
        at: usize,
        value: &DeValue<'_>,
        known: &[&str],
    ) {
        if name == "keys" {
            return self.keys.add(of, full, at, value);
        }
        let Some(table) = TABLES.into_iter().find(|table| *table == name) else {
            // The name can be a wrong `tui`.
            self.written.has_own_mistake |= of == Of::Both;
            return self.wrong(of, at, format!("{full}: {}", unknown(known)));
        };
        let known = Setting::ALL.into_iter().filter(|it| it.name().0 == table);
        let Some(entries) = value.as_table() else {
            let found = value.type_str();
            self.wrong(of, at, format!("{full}: expected a table, found {found}"));
            return;
        };
        for (key, value) in entries {
            let (at, key) = (key.span().start, key.get_ref());
            let Some(setting) = known.clone().find(|it| it.name().1 == key.as_ref()) else {
                let known: Vec<_> = known.clone().map(|it| it.name().1).collect();
                self.wrong(of, at, format!("{full}.{key}: {}", unknown(&known)));
                continue;
            };
            let Some(is_on) = value.get_ref().as_bool() else {
                let found = value.get_ref().type_str();
                let what = format!("{full}.{key}: expected a boolean, found {found}");
                self.wrong(of, at, what);
                continue;
            };
            let used = Used {
                is_on,
                source: Source::File(line_of(self.text, at)),
            };
            match of {
                Of::Both => self.written.chosen.insert(setting, used),
                Of::Tui => self.written.own.insert(setting, used),
                Of::Gui => None,
            };
        }
    }
}

fn unknown(known: &[&str]) -> String {
    format!("unknown name, expected one of: {}", known.join(", "))
}

/// What is wrong in `text`, the content of the file.
#[must_use]
pub fn check(text: &str) -> Vec<Problem> {
    read(text).map_or_else(|problem| vec![problem], |written| written.problems)
}

/// Where a value comes from.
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

/// The value of a setting that is in use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Used {
    pub is_on: bool,
    pub source: Source,
}

const DEFAULT: Used = Used {
    is_on: true,
    source: Source::Default,
};

/// What there is to say after the file was read.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Said {
    /// The settings that have another value now.
    pub took: Vec<(Setting, bool)>,
    /// The actions that have other keys now, with those as the file has them.
    pub took_keys: Vec<(KeyName, String)>,
    /// What is wrong, each without a full stop.
    pub wrong: Vec<String>,
    /// Whether something was wrong before and nothing is now.
    pub is_right_again: bool,
}

impl Said {
    /// What there is to say if nobody has heard this before `next` came.
    #[must_use]
    pub fn and_then(mut self, next: Self) -> Self {
        let is_old = |(setting, _): &(Setting, bool)| next.took.iter().any(|(it, _)| it == setting);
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

/// The settings in use.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InUse {
    /// In the order of [`Setting::ALL`].
    used: [Used; Setting::ALL.len()],
    /// Those of them whose line is for only the terminal UI.
    own: BTreeSet<Setting>,
    keys: Keys,
    is_wrong: bool,
}

/// Each setting is its default.
impl Default for InUse {
    fn default() -> Self {
        Self {
            used: [DEFAULT; Setting::ALL.len()],
            own: BTreeSet::new(),
            keys: Keys::default(),
            is_wrong: false,
        }
    }
}

impl InUse {
    /// The settings to begin with, and what is wrong in the file.
    #[must_use]
    pub fn begin(look: &Look) -> (Self, Vec<String>) {
        let mut this = Self::default();
        let written = match look {
            Look::Missing => Ok(Written::default()),
            Look::Unreadable(problem) => Err(problem.clone()),
            Look::Text(text) => read(text),
        };
        let written = written.unwrap_or_else(|problem| Written {
            problems: vec![problem],
            ..Written::default()
        });
        let wrong = this.apply(&written).wrong;
        (this, wrong)
    }

    /// Takes in that the file is now as `look` says. If nothing in it can be used, because it is
    /// gone, empty, or not TOML, every setting stays as it is in use. While the file has a
    /// mistake, so does each that has no line in it, because its name may be the mistake.
    pub fn change(&mut self, look: &Look) -> Said {
        let problem = match look {
            Look::Text(text) if !text.trim().is_empty() => match read(text) {
                Ok(written) => return self.apply(&written),
                Err(problem) => problem,
            },
            Look::Unreadable(problem) => problem.clone(),
            // Nothing in use is from the file, so nobody misses it.
            _ if !self.uses_the_file() => return Said::default(),
            Look::Text(_) => Problem::of_the_file("is empty"),
            Look::Missing => Problem::of_the_file("is gone"),
        };
        self.is_wrong = true;
        Said {
            wrong: vec![format!("{problem}. The settings in use stay")],
            ..Said::default()
        }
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
            // Its line for only the terminal UI may be the one with the mistake.
            let stays = own.is_none() && written.has_own_mistake && self.own.contains(&setting);
            let now = if stays {
                *used
            } else if let Some(&now) = own.or_else(|| written.chosen.get(&setting)) {
                now
            } else if written.has_mistake && used.source != Source::Default {
                *used
            } else {
                DEFAULT
            };
            if now.is_on != used.is_on {
                took.push((setting, now.is_on));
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
    pub fn is_on(&self, setting: Setting) -> bool {
        self.used[setting as usize].is_on
    }

    /// Every setting with its value and where that comes from.
    pub fn all(&self) -> impl Iterator<Item = (Setting, Used)> {
        Setting::ALL.into_iter().zip(self.used)
    }
}

#[cfg(test)]
mod tests;
