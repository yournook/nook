//! The keys that a person can change, from `[keys.board]` and the tables of the other windows in
//! `~/.nook/ui.toml`.
//! `docs/terminal-ui/keys.md` has the format and every name.
//!
//! [`KeyAction`] is the one table of what they do. Pressing, the row of keys, the list of keys,
//! the help, and `nook ui` all read it, so none of them has a letter of its own.

mod in_use;
mod sequence;

use std::fmt;

use toml::Spanned;
use toml::de::{DeTable, DeValue};

use super::unknown;
pub use in_use::{KeyName, Keys, Window};
pub use sequence::Sequence;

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

/// What does something on a screen without being an action, so that no action can have it there.
const FIXED: [(Screen, &str); 5] = [
    (Board, "0 1 2 3 4 5 6 7 8 9"),
    (Projects, "0 1 2 3 4 5 6 7 8 9"),
    (Talk, "ctrl+g"),
    // What can be done then says why it cannot be done while the agent works, with the same key.
    (Ended, "ctrl+g"),
    (Lead, "ctrl+g"),
];

impl Screen {
    /// Whether `key` does something here that cannot be changed.
    fn has_for_itself(self, key: Key) -> bool {
        let name = key.to_string();
        let mut all = FIXED.iter().filter(|(screen, _)| *screen == self);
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
/// What a key closes.
const WINDOWS: &[Screen] = &[Details, Closed, Talk, Ended, Lead];
/// Where something moves by half of its height.
const LONG: &[Screen] = &[Board, Details, Closed, Talk, Ended, Lead];
const SIDES: &[Screen] = &[Board, Details, Projects];
/// Where there is something to open, or to go on with.
const OPENS: &[Screen] = &[Board, Details, Closed, Talk, Lead, Projects];
/// What has another part beside its terminal.
const PARTS: &[Screen] = &[Talk, Ended, Lead];

struct Row {
    verb: &'static str,
    keys: &'static [&'static str],
    on: &'static [Screen],
    label: &'static str,
}

macro_rules! actions {
    ($($name:ident $verb:literal $keys:expr, $on:expr, $label:literal;)*) => {
        /// Something that a key does, in one window or in several.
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
    Open "open" ["enter"], OPENS, "open what is chosen, or go on with it";
    Back "back" ["q"], WINDOWS, "one step back";
    Down "down" ["j", "down"], EVERYWHERE, "one down";
    Up "up" ["k", "up"], EVERYWHERE, "one up";
    Left "left" ["h", "left"], SIDES, "to the left, or back from the projects";
    Right "right" ["l", "right"], SIDES, "to the right";
    First "first" ["g", "home"], EVERYWHERE, "to the first, or to the start";
    Last "last" ["G", "end"], EVERYWHERE, "to the last, or to the end";
    HalfDown "half_down" ["ctrl+d"], LONG, "3 cards or half of the height down";
    HalfUp "half_up" ["ctrl+u"], LONG, "3 cards or half of the height up";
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
    Talk "talk" ["i"], EVERYWHERE, "talk to an agent or a lead";
    // After `talk`, which they need for their defaults.
    TalkToTask "talk_to_task" ["i t"], &[Board], "talk to the agent of the task";
    TalkToProject "talk_to_project" ["i p"], &[Board], "talk to the lead of the project";
    TalkToGroup "talk_to_group" ["i g"], &[Board], "talk to the lead of the group";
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
    OtherOutput "other_output" ["e"], &[Details], "the other output of a log";
    OtherPart "other_part" ["d"], PARTS, "the changes or the notes, or the terminal again";
    Decided "decided" ["a"], &[Screen::Talk], "mark the task as decided, or not";
    Finish "finish" ["f"], &[Screen::Talk], "end the conversation";
    Clear "clear" ["c"], &[Lead], "clear the conversation";
    AddProject "add_project" ["n"], &[Screen::Projects], "add a project";
    EditProject "edit_project" ["e"], &[Screen::Projects], "change the name and the group";
    StopProject "stop_project" ["s"], &[Screen::Projects], "stop the project, or start it again";
    AllowRetries "allow_retries" ["r"], &[Screen::Projects], "allow the retries of the project again";
    Fold "fold" ["z"], &[Screen::Projects], "fold or unfold the group";
    RemoveProject "remove_project" ["D"], &[Screen::Projects], "remove the project or the group";
}

impl KeyAction {
    fn row(self) -> &'static Row {
        &ROWS[self as usize]
    }

    /// The action that every table of the file calls `verb`.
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

    /// Whether its default is a key after each of [`KeyAction::Talk`], whichever that has.
    fn follows_talk(self) -> bool {
        matches!(
            self,
            Self::TalkToTask | Self::TalkToProject | Self::TalkToGroup
        )
    }

    /// Its default keys if `talk` has those.
    fn defaults(self, talk: &[Sequence]) -> Vec<Sequence> {
        let keys = self.row().keys.iter();
        let keys = keys.filter_map(|keys| Sequence::read(keys, Reader::Terminal).ok());
        if !self.follows_talk() {
            return keys.collect();
        }
        keys.flat_map(|keys| {
            let after = move |talk: &Sequence| Sequence {
                first: talk.first,
                ..keys
            };
            talk.iter().map(after)
        })
        .collect()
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
fn is_kept_by_macos(key: Key) -> bool {
    key.ctrl && matches!(key.code, Code::Named("up" | "down" | "left" | "right"))
}

/// The keys as the file has them.
fn as_written(keys: &[Sequence]) -> String {
    let quoted = |keys: &Sequence| toml::Value::from(keys.to_string()).to_string();
    let all: Vec<_> = keys.iter().map(quoted).collect();
    match all.as_slice() {
        [key] => key.clone(),
        _ => format!("[{}]", all.join(", ")),
    }
}

/// A line of the file that gives an action its keys.
#[derive(Debug)]
struct Line {
    /// The one of its table.
    window: Window,
    action: KeyAction,
    keys: Vec<Sequence>,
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
        let Some(windows) = value.as_table() else {
            let found = value.type_str();
            let what = format!("{name}: expected a table, found {found}");
            self.problems.push((at, what));
            return;
        };
        for (window, value) in windows {
            let (at, window, value) = (window.span().start, window.get_ref(), value.get_ref());
            let name = format!("{name}.{window}");
            let known = Window::ALL.into_iter().find(|it| it.name() == window);
            let why = match (known, value.as_table()) {
                (Some(window), Some(actions)) => {
                    self.add_actions(of, window, &name, actions);
                    continue;
                }
                (Some(_), None) => format!("expected a table, found {}", value.type_str()),
                (None, _) => unknown(&Window::ALL.map(Window::name)),
            };
            self.problems.push((at, format!("{name}: {why}")));
        }
    }

    fn add_actions(&mut self, of: Of, window: Window, name: &str, actions: &DeTable<'_>) {
        for (verb, value) in actions {
            let (at, verb) = (verb.span().start, verb.get_ref());
            let action = match KeyAction::named(verb) {
                Some(action) if window.has(action) => Ok(action),
                Some(_) => Err(format!("it does nothing {window}")),
                None => Err("unknown name. `nook ui` lists all of them".to_owned()),
            };
            let read = action.and_then(|action| {
                let keys = keys_in(value, of)?;
                can_have(window, action, &keys).map(|()| (action, keys))
            });
            match read {
                Ok((action, keys)) => self.lines.push(Line {
                    window,
                    action,
                    keys,
                    at,
                    of,
                }),
                Err(why) => self.problems.push((at, format!("{name}.{verb}: {why}"))),
            }
        }
    }
}

/// Whether `keys` make sense for `action` in the table of `window`, whatever other lines there are.
fn can_have(window: Window, action: KeyAction, keys: &[Sequence]) -> Result<(), String> {
    let two = keys.iter().find(|keys| keys.then.is_some());
    if let Some(two) = two
        && (window, action) == (Window::Board, KeyAction::Talk)
    {
        let why = "it needs a single key here, because on the board another one follows it";
        return Err(format!("`{two}`: {why}"));
    }
    let mut pairs = { keys.iter() }.flat_map(|one| keys.iter().map(move |other| (one, other)));
    match pairs.find(|(one, other)| one != other && one.begins(**other)) {
        Some((one, other)) => Err(format!("{other} begins with {one}, which does it already")),
        None => Ok(()),
    }
}

fn keys_in(value: &Spanned<DeValue<'_>>, of: Of) -> Result<Vec<Sequence>, String> {
    let reader = match of {
        Of::Gui => Reader::Gui,
        Of::Tui | Of::Both => Reader::Terminal,
    };
    let one = |value: &DeValue<'_>| {
        let found = value.type_str();
        let expected = || format!("expected a key or a list of keys, found {found}");
        Sequence::read(value.as_str().ok_or_else(expected)?, reader)
    };
    let value = value.get_ref();
    let keys = match value.as_array() {
        Some(all) => all.iter().map(|it| one(it.get_ref())).collect(),
        None => one(value).map(|key| vec![key]),
    }?;
    if !keys.is_empty() && keys.iter().all(Sequence::is_kept_by_macos) {
        let keys = as_written(&keys);
        let why = "macOS keeps it for itself, so the action needs another key too";
        return Err(format!("{keys}: {why}"));
    }
    Ok(keys)
}

#[cfg(test)]
mod tests;
