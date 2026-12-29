//! The keys that a person can change, from `[keys.board]` of `~/.nook/ui.toml`.
//! `docs/terminal-ui/keys.md` has the format and every name.
//!
//! [`KeyAction`] is the one table of what they do. Pressing, the row of keys, the list of keys,
//! the help, and `nook ui` all read it, so none of them has a letter of its own.

use std::fmt;

use toml::Spanned;
use toml::de::{DeTable, DeValue};

use super::Source;

/// Where a key is pressed. One key does one thing on each.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Screen {
    Board,
    Details,
    Closed,
    /// The conversation with the agent of a task, while it is open.
    Talk,
    /// The same when it is not open, so that the result can be decided.
    Ended,
    Lead,
    /// The list of projects, while it has the keys.
    Projects,
}

use Screen::{Board, Closed, Details, Ended, Lead, Projects, Talk};

impl fmt::Display for Screen {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Board => "on the board",
            Self::Details => "in the details of a task",
            Self::Closed => "in the list of the closed tasks",
            Self::Talk | Self::Ended => "in the conversation with an agent",
            Self::Lead => "in the conversation with a lead",
            Self::Projects => "in the list of projects",
        })
    }
}

/// The keys that each screen has for itself. They cannot be changed yet.
const OWN: [(Screen, &str); 7] = [
    (Board, "0 1 2 3 4 5 6 7 8 9"),
    (
        Details,
        "q j k g G h l e enter down up left right home end ctrl+d ctrl+u",
    ),
    (Closed, "q j k g G enter down up home end ctrl+d ctrl+u"),
    (
        Talk,
        "q j k g G d a f enter down up home end ctrl+d ctrl+u ctrl+g",
    ),
    (Ended, "q j k g G d down up home end ctrl+d ctrl+u"),
    (
        Lead,
        "q j k g G d i c enter down up home end ctrl+d ctrl+u ctrl+g",
    ),
    (
        Projects,
        "0 1 2 3 4 5 6 7 8 9 j k g G h l i n e s r z D enter down up left right home end",
    ),
];

impl Screen {
    /// Whether `key` does something here that cannot be changed.
    #[must_use]
    pub fn has_for_itself(self, key: Key) -> bool {
        let name = key.to_string();
        let mut all = OWN.iter().filter(|(screen, _)| *screen == self);
        all.any(|(_, keys)| keys.split(' ').any(|own| own == name))
    }
}

const EVERYWHERE: &[Screen] = &[Board, Details, Closed, Talk, Ended, Lead, Projects];
/// Where a task is shown.
const TASK: &[Screen] = &[Board, Details, Closed, Talk, Ended];
/// Where a task is shown that no agent works on now.
const RESULT: &[Screen] = &[Board, Details, Closed, Ended];
const SEARCH: &[Screen] = &[Board, Details, Closed];
const LISTS: &[Screen] = &[Board, Projects];

struct Row {
    verb: &'static str,
    keys: &'static [&'static str],
    on: &'static [Screen],
    label: &'static str,
}

macro_rules! actions {
    ($($name:ident $verb:literal $keys:expr, $on:expr, $label:literal;)*) => {
        /// Something that a key of `[keys.board]` does.
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum KeyAction {
            $($name),*
        }

        impl KeyAction {
            pub const ALL: &[Self] = &[$(Self::$name),*];
        }

        /// In the order of [`KeyAction::ALL`].
        const ROWS: &[Row] = &[$(Row {
            verb: $verb,
            keys: &$keys,
            on: $on,
            label: $label,
        }),*];
    };
}

actions! {
    Menu "menu" ["space"], EVERYWHERE, "the list of keys";
    Help "help" ["?"], EVERYWHERE, "the help";
    Leave "leave" ["q"], LISTS, "leave nook, pressed twice";
    Open "open" ["enter"], &[Board], "open the task";
    Down "down" ["j", "down"], &[Board], "the next card";
    Up "up" ["k", "up"], &[Board], "the previous card";
    Left "left" ["h", "left"], &[Board], "the column at the left, or the projects";
    Right "right" ["l", "right"], &[Board], "the column at the right";
    First "first" ["g", "home"], &[Board], "the first card";
    Last "last" ["G", "end"], &[Board], "the last card";
    HalfDown "half_down" ["ctrl+d"], &[Board], "3 cards down";
    HalfUp "half_up" ["ctrl+u"], &[Board], "3 cards up";
    NextNeeding "next_needing" ["tab"], &[Board, Details], "the next task that needs you";
    PreviousNeeding "previous_needing" ["shift+tab"], &[Board, Details], "the one before";
    Projects "projects" ["ctrl+p"], LISTS, "go to the list of projects, or back";
    NextProject "next_project" ["ctrl+j", "ctrl+down"], LISTS, "the next project";
    PreviousProject "previous_project" ["ctrl+k", "ctrl+up"], LISTS, "the previous project";
    SwitchList "switch_list" ["b"], LISTS, "hide or show the list of projects";
    Closed "closed" ["v"], &[Board, Screen::Closed], "the closed tasks";
    Usage "usage" ["u"], LISTS, "the usage of your plan";
    WaitingIssues "waiting_issues" ["A"], &[Board], "the issues that wait for you";
    ReadIssues "read_issues" ["S"], &[Board], "read the issues now";
    Find "find" ["/"], SEARCH, "find";
    // Before `new`, which has the same key: this one counts only during a search.
    NextMatch "next_match" ["n"], SEARCH, "the next match, during a search";
    PreviousMatch "previous_match" ["N"], SEARCH, "the previous match, during a search";
    New "new" ["n"], TASK, "a new task";
    Command "command" [":"], TASK, "type a command";
    Talk "talk" ["i"], TASK, "talk to an agent or a lead";
    Asked "asked" ["o"], TASK, "what the task was asked";
    Page "page" ["O"], TASK, "open the pull request or the issue on GitHub";
    Number "number" ["P"], TASK, "show the pull request or the issue";
    IssueFromNote "issue_from_note" ["I"], TASK, "open an issue from the note";
    Behind "behind" ["B"], TASK, "plan what is stuck behind the task";
    Approve "approve" ["a"], RESULT, "approve";
    Reject "reject" ["r"], RESULT, "reject";
    Stop "stop" ["s"], TASK, "stop the run, or a planned resume";
    Change "change" ["C"], RESULT, "change the priority and the earlier tasks";
    Fix "fix" ["f"], RESULT, "let the agent fix it";
    Resume "resume" ["t"], RESULT, "resume the conversation";
    Retry "retry" ["T"], RESULT, "retry in a new conversation";
    Prompt "prompt" ["E"], RESULT, "change what the task is asked";
    Update "update" ["U"], RESULT, "bring in what the earlier tasks have now";
    Recheck "recheck" ["c"], RESULT, "run the gates or the checks on GitHub again";
    PullRequest "pull_request" ["p"], RESULT, "open a pull request, or push to it";
    Merge "merge" ["m"], RESULT, "merge the pull request";
    // Also while an agent talks about a task that has one already.
    ClosePullRequest "close_pull_request" ["X"], TASK, "close the pull request";
    Drop "drop" ["D"], TASK, "drop the task";
}

impl KeyAction {
    fn row(self) -> &'static Row {
        &ROWS[self as usize]
    }

    /// The action that the file calls `keys.board.<verb>`.
    #[must_use]
    pub fn named(verb: &str) -> Option<Self> {
        Self::ALL.iter().copied().find(|it| it.verb() == verb)
    }

    #[must_use]
    pub fn verb(self) -> &'static str {
        self.row().verb
    }

    /// What it does, in a few words.
    #[must_use]
    pub fn label(self) -> &'static str {
        self.row().label
    }

    #[must_use]
    pub fn works(self, screen: Screen) -> bool {
        self.row().on.contains(&screen)
    }

    fn defaults(self) -> Vec<Key> {
        let keys = self.row().keys.iter();
        keys.filter_map(|key| parse(key, Reader::Terminal).ok())
            .collect()
    }

    /// Whether one key cannot do both.
    fn excludes(self, other: Self) -> bool {
        let takes_turns = |a, b| (a, b) == (Self::New, Self::NextMatch);
        self != other
            && !takes_turns(self, other)
            && !takes_turns(other, self)
            && self.row().on.iter().any(|&screen| other.works(screen))
    }
}

/// As the file has it.
impl fmt::Display for KeyAction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "keys.board.{}", self.verb())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Code {
    /// A capital letter is one with shift.
    Char(char),
    F(u8),
    /// One of those with a name, such as `enter`.
    Named(&'static str),
}

/// The keys with a name, apart from `space` and `f1` to `f12`.
const NAMES: [&str; 14] = [
    "enter",
    "esc",
    "tab",
    "backspace",
    "delete",
    "insert",
    "home",
    "end",
    "pageup",
    "pagedown",
    "up",
    "down",
    "left",
    "right",
];

/// A key with what is held down.
#[allow(
    clippy::struct_excessive_bools,
    reason = "each of them is held or not, apart from the others"
)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Key {
    pub code: Code,
    pub ctrl: bool,
    pub alt: bool,
    /// Never with a character, which is another one then.
    pub shift: bool,
    /// Only in the GUI.
    pub cmd: bool,
}

impl fmt::Display for Key {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (is_held, name) in [
            (self.ctrl, "ctrl+"),
            (self.alt, "alt+"),
            (self.shift, "shift+"),
            (self.cmd, "cmd+"),
        ] {
            f.write_str(if is_held { name } else { "" })?;
        }
        match self.code {
            Code::Char(' ') => f.write_str("space"),
            Code::Char(char) => write!(f, "{char}"),
            Code::F(number) => write!(f, "f{number}"),
            Code::Named(name) => f.write_str(name),
        }
    }
}

/// Who gets the key.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Reader {
    Terminal,
    Gui,
}

fn code(text: &str) -> Option<Code> {
    let mut chars = text.chars();
    if let (Some(char), None) = (chars.next(), chars.next()) {
        return char.is_ascii_graphic().then_some(Code::Char(char));
    }
    if text == "space" {
        return Some(Code::Char(' '));
    }
    let number = text.strip_prefix('f').and_then(|it| it.parse().ok());
    if let Some(number @ 1..=12) = number {
        return Some(Code::F(number));
    }
    let name = NAMES.into_iter().find(|name| *name == text);
    name.map(Code::Named)
}

fn parse(text: &str, reader: Reader) -> Result<Key, String> {
    if text.split_whitespace().count() > 1 {
        let why = "two keys one after the other cannot be used yet";
        return Err(format!("`{text}`: {why}"));
    }
    let unknown = || format!("`{text}` is no key, expected one such as a, ctrl+a, enter, or f5");
    let mut key = Key {
        code: Code::Char(' '),
        ctrl: false,
        alt: false,
        shift: false,
        cmd: false,
    };
    let mut rest = text;
    // The last `+` of `ctrl++` is the key.
    while let Some((held, after)) = rest.split_once('+').filter(|(_, after)| !after.is_empty()) {
        match held {
            "ctrl" => key.ctrl = true,
            "alt" => key.alt = true,
            "shift" => key.shift = true,
            "cmd" if reader == Reader::Gui => key.cmd = true,
            "cmd" => return Err(format!("`{text}`: a terminal never sends cmd")),
            _ => return Err(unknown()),
        }
        rest = after;
    }
    key.code = code(rest).ok_or_else(unknown)?;
    if let Code::Char(char) = key.code
        && key.shift
    {
        if !char.is_ascii_alphabetic() {
            return Err(format!("`{text}`: write the character that shift makes"));
        }
        key.code = Code::Char(char.to_ascii_uppercase());
        key.shift = false;
    }
    if reader == Reader::Terminal {
        sent_apart(key).map_err(|why| format!("`{text}`: {why}"))?;
    }
    Ok(key)
}

/// Whether a terminal sends `key` as itself and nook does not keep it, or why not.
fn sent_apart(key: Key) -> Result<(), String> {
    let same = |other| Err(format!("a terminal sends the same for it and {other}"));
    match (key.ctrl, key.alt, key.shift, key.code) {
        (false, false, false, Code::Named("esc")) => {
            Err("esc always goes back, and cannot be changed".to_owned())
        }
        (true, false, false, Code::Char('c')) => {
            Err("ctrl+c twice always leaves nook, and cannot be changed".to_owned())
        }
        (true, false, false, Code::Char('i')) => same("tab"),
        (true, false, false, Code::Char('m')) => same("enter"),
        (true, false, false, Code::Char('[')) => same("esc"),
        (
            true,
            false,
            false,
            Code::Char(' ' | 'a'..='z') | Code::Named("up" | "down" | "left" | "right"),
        )
        // `alt+O` and `alt+[` are how other keys begin.
        | (false, true, false, Code::Char('a'..='z' | '0'..='9'))
        | (false, false, true, Code::Named("tab"))
        | (false, false, false, _) => Ok(()),
        _ => Err("not every terminal sends it as a key of its own".to_owned()),
    }
}

/// Whether macOS takes the key for itself, unless a person changes that in its settings.
fn is_kept_by_macos(key: &Key) -> bool {
    key.ctrl && matches!(key.code, Code::Named("up" | "down" | "left" | "right"))
}

/// The keys as the file has them.
fn as_written(keys: &[Key]) -> String {
    let quoted = |key: &Key| toml::Value::from(key.to_string()).to_string();
    let all: Vec<_> = keys.iter().map(quoted).collect();
    match all.as_slice() {
        [key] => key.clone(),
        _ => format!("[{}]", all.join(", ")),
    }
}

/// A line of the file that gives an action its keys.
#[derive(Debug)]
struct Line {
    action: KeyAction,
    keys: Vec<Key>,
    /// Where it begins in the file.
    at: usize,
    of: Of,
}

/// Who the keys of a table are for. The first one wins.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Of {
    Tui,
    Both,
    /// Only the form of these is checked.
    Gui,
}

/// The lines about keys, and what is wrong with others, each with its place in the file.
#[derive(Debug, Default)]
pub(super) struct Found {
    lines: Vec<Line>,
    pub(super) problems: Vec<(usize, String)>,
}

impl Found {
    /// Takes in a table of keys, whose name is `name`, such as `tui.keys`.
    pub(super) fn add(&mut self, of: Of, name: &str, at: usize, value: &DeValue<'_>) {
        let Some(screens) = value.as_table() else {
            let found = value.type_str();
            let what = format!("{name}: expected a table, found {found}");
            self.problems.push((at, what));
            return;
        };
        for (screen, value) in screens {
            let name = format!("{name}.{}", screen.get_ref());
            match value.get_ref().as_table() {
                Some(actions) if screen.get_ref() == "board" => {
                    self.add_actions(of, &name, actions);
                }
                _ => {
                    let what = format!("{name}: only the table [keys.board] can have keys yet");
                    self.problems.push((screen.span().start, what));
                }
            }
        }
    }

    fn add_actions(&mut self, of: Of, name: &str, actions: &DeTable<'_>) {
        for (verb, value) in actions {
            let (at, verb) = (verb.span().start, verb.get_ref());
            let action = KeyAction::named(verb)
                .ok_or_else(|| "unknown name. `nook ui` lists all of them".to_owned());
            match action.and_then(|action| Ok((action, keys_in(value, of)?))) {
                Ok((action, keys)) => self.lines.push(Line {
                    action,
                    keys,
                    at,
                    of,
                }),
                Err(why) => self.problems.push((at, format!("{name}.{verb}: {why}"))),
            }
        }
    }

    /// Which keys are in use then. A line that clashes with one before it is left out, and what
    /// has no line keeps those of its defaults that no line took.
    pub(super) fn settle(&mut self, line_of: impl Fn(usize) -> usize) -> Keys {
        self.lines.retain(|line| line.of != Of::Gui);
        self.lines.sort_by_key(|line| (line.of, line.at));
        let mut taken: Vec<Line> = Vec::new();
        for line in self.lines.drain(..) {
            if taken.iter().any(|other| other.action == line.action) {
                continue;
            }
            if let Some(why) = clash(&line, &taken, &line_of) {
                let what = format!("{}: {why}", line.action);
                self.problems.push((line.at, what));
            } else {
                taken.push(line);
            }
        }
        let used = KeyAction::ALL.iter().map(|&action| {
            if let Some(line) = taken.iter().find(|line| line.action == action) {
                return (line.keys.clone(), Source::File(line_of(line.at)));
            }
            let line_with = |key: &Key| {
                let mut lines = taken.iter();
                lines.find(|line| line.action.excludes(action) && line.keys.contains(key))
            };
            let defaults = action.defaults();
            let free = defaults.iter().copied();
            let free: Vec<_> = free.filter(|key| line_with(key).is_none()).collect();
            let mut lost = defaults.iter();
            let lost = lost.find_map(|key| Some((key, line_with(key)?)));
            // One that macOS keeps is of no use alone, as in a line.
            if let Some((key, line)) = lost.filter(|_| free.iter().all(is_kept_by_macos)) {
                let has = if free.is_empty() {
                    "no key".to_owned()
                } else {
                    let left = as_written(&free);
                    format!("only {left}, which macOS keeps for itself")
                };
                let what = format!("{}: it has {key} now, so {action} has {has}", line.action);
                self.problems.push((line.at, what));
            }
            (free, Source::Default)
        });
        Keys {
            used: used.collect(),
        }
    }
}

fn keys_in(value: &Spanned<DeValue<'_>>, of: Of) -> Result<Vec<Key>, String> {
    let reader = match of {
        Of::Gui => Reader::Gui,
        Of::Tui | Of::Both => Reader::Terminal,
    };
    let one = |value: &DeValue<'_>| {
        let found = value.type_str();
        let expected = || format!("expected a key or a list of keys, found {found}");
        parse(value.as_str().ok_or_else(expected)?, reader)
    };
    let value = value.get_ref();
    let keys = match value.as_array() {
        Some(all) => all.iter().map(|it| one(it.get_ref())).collect(),
        None => one(value).map(|key| vec![key]),
    }?;
    if !keys.is_empty() && keys.iter().all(is_kept_by_macos) {
        let keys = as_written(&keys);
        let why = "macOS keeps it for itself, so the action needs another key too";
        return Err(format!("{keys}: {why}"));
    }
    Ok(keys)
}

/// Why `line` cannot be used beside those `taken` before it.
fn clash(line: &Line, taken: &[Line], line_of: impl Fn(usize) -> usize) -> Option<String> {
    line.keys.iter().find_map(|key| {
        let mut screens = line.action.row().on.iter();
        if let Some(screen) = screens.find(|screen| screen.has_for_itself(*key)) {
            return Some(format!("{key} does something else {screen}"));
        }
        let mut others = taken.iter().filter(|it| it.action.excludes(line.action));
        let other = others.find(|it| it.keys.contains(key))?;
        let (action, line) = (other.action, line_of(other.at));
        Some(format!("{key} is the key of {action} in line {line}"))
    })
}

/// The keys in use.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Keys {
    /// In the order of [`KeyAction::ALL`].
    used: Vec<(Vec<Key>, Source)>,
}

impl Default for Keys {
    fn default() -> Self {
        Found::default().settle(|at| at)
    }
}

impl Keys {
    #[must_use]
    pub fn of(&self, action: KeyAction) -> &[Key] {
        &self.used[action as usize].0
    }

    /// Every action with its keys as the file would have them, and where they come from.
    pub fn all(&self) -> impl Iterator<Item = (KeyAction, String, Source)> {
        let used = KeyAction::ALL.iter().zip(&self.used);
        used.map(|(&action, (keys, source))| (action, as_written(keys), *source))
    }

    /// What `key` does on `screen`, where something is searched for if `searches`.
    #[must_use]
    pub fn action(&self, screen: Screen, key: Key, searches: bool) -> Option<KeyAction> {
        let mut all = KeyAction::ALL.iter().copied();
        all.find(|&action| {
            action.works(screen)
                && (action != KeyAction::NextMatch || searches)
                && self.of(action).contains(&key)
        })
    }

    /// The actions that have other keys in `now`, with those.
    pub(super) fn changed(&self, now: &Self) -> Vec<(KeyAction, String)> {
        let both = self.all().zip(now.all());
        both.filter(|((_, before, _), (_, now, _))| before != now)
            .map(|(_, (action, keys, _))| (action, keys))
            .collect()
    }

    pub(super) fn use_the_file(&self) -> bool {
        let mut used = self.used.iter();
        used.any(|(_, source)| matches!(source, Source::File(_)))
    }
}

#[cfg(test)]
mod tests;
