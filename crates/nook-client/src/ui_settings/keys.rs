//! The keys that a person can change in `~/.nook/ui.toml`. `docs/terminal-ui/keys.md` has the
//! format and every name.
//!
//! [`KeyAction`] is the one table of what they do. Everything that reads or shows a key uses it, so
//! that nothing has a letter of its own.

mod in_use;
mod sequence;

use std::fmt;

use nook_words::say;
use toml::Spanned;
use toml::de::{DeTable, DeValue};

use super::{For, Interface, no_table, unknown};
pub(super) use in_use::says_fixed;
pub use in_use::{KeyName, Keys, Window};
pub use sequence::Sequence;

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
    /// The terminal of the person.
    Shell,
    Projects,
}

use Screen::{Board, Closed, Details, Ended, Lead, Projects, Shell, Talk};

impl fmt::Display for Screen {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Board => say!("on the board"),
            Self::Details => say!("in the details of a task"),
            Self::Closed => say!("in the list of the closed tasks"),
            Self::Talk | Self::Ended => say!("in the conversation with an agent"),
            Self::Lead => say!("in the conversation with a lead"),
            Self::Shell => say!("in a terminal"),
            Self::Projects => say!("in the list of projects"),
        })
    }
}

/// What does something there without being an action, so that no action can have it.
const FIXED: [(Screen, &str); 6] = [
    (Board, "0 1 2 3 4 5 6 7 8 9"),
    (Projects, "0 1 2 3 4 5 6 7 8 9"),
    (Talk, "ctrl+g"),
    // What can be done then says why it cannot be done while the agent works, with the same key.
    (Ended, "ctrl+g"),
    (Lead, "ctrl+g"),
    (Shell, "ctrl+g"),
];

impl Screen {
    fn has_for_itself(self, key: Key) -> bool {
        let name = key.to_string();
        let mut all = FIXED.iter().filter(|(screen, _)| *screen == self);
        all.any(|(_, keys)| keys.split(' ').any(|own| own == name))
    }
}

const EVERYWHERE: &[Screen] = &[Board, Details, Closed, Talk, Ended, Lead, Shell, Projects];
const TALKS: &[Screen] = &[Board, Details, Closed, Talk, Ended, Lead, Projects];
/// Where a task or a project can be chosen that has a terminal.
const TERMINALS: &[Screen] = &[Board, Details, Talk, Ended, Shell, Projects];
const TASK: &[Screen] = &[Board, Details, Closed, Talk, Ended];
/// Where a task is shown that no agent works on now.
const RESULT: &[Screen] = &[Board, Details, Closed, Ended];
const SEARCH: &[Screen] = &[Board, Details, Closed];
const LISTS: &[Screen] = &[Board, Projects];
const WINDOWS: &[Screen] = &[Details, Closed, Talk, Ended, Lead, Shell];
/// Where something moves by half of its height.
const LONG: &[Screen] = &[Board, Details, Closed, Talk, Ended, Lead, Shell];
const SIDES: &[Screen] = &[Board, Details, Projects];
const OPENS: &[Screen] = &[Board, Details, Closed, Talk, Lead, Shell, Projects];
/// What has another part beside its terminal.
const PARTS: &[Screen] = &[Talk, Ended];

struct Row {
    verb: &'static str,
    keys: &'static [&'static str],
    on: &'static [Screen],
}

macro_rules! actions {
    ($($name:ident $verb:literal $keys:expr, $on:expr, $label:expr;)*) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum KeyAction {
            $($name),*
        }

        impl KeyAction {
            pub const ALL: &[Self] = &[$(Self::$name),*];

            /// In the language of now.
            #[must_use]
            pub fn label(self) -> &'static str {
                match self {
                    $(Self::$name => $label),*
                }
            }
        }

        /// In the order of [`KeyAction::ALL`].
        const ROWS: &[Row] = &[$(Row {
            verb: $verb,
            keys: &$keys,
            on: $on,
        }),*];
    };
}

actions! {
    Menu "menu" ["space"], EVERYWHERE, say!("the list of keys");
    Help "help" ["?"], EVERYWHERE, say!("the help");
    Leave "leave" ["q"], LISTS, say!("leave nook, pressed twice");
    Open "open" ["enter"], OPENS, say!("open what is chosen, or go on with it");
    Back "back" ["q"], WINDOWS, say!("one step back");
    Down "down" ["j", "down"], EVERYWHERE, say!("one down");
    Up "up" ["k", "up"], EVERYWHERE, say!("one up");
    Left "left" ["h", "left"], SIDES, say!("to the left, or back from the projects");
    Right "right" ["l", "right"], SIDES, say!("to the right");
    First "first" ["g", "home"], EVERYWHERE, say!("to the first, or to the start");
    Last "last" ["G", "end"], EVERYWHERE, say!("to the last, or to the end");
    HalfDown "half_down" ["ctrl+d"], LONG, say!("3 tasks or half of the height down");
    HalfUp "half_up" ["ctrl+u"], LONG, say!("3 tasks or half of the height up");
    NextNeeding "next_needing" ["tab"], &[Board, Details], say!("the next task that needs you");
    PreviousNeeding "previous_needing" ["shift+tab"], &[Board, Details], say!("the one before");
    Projects "projects" ["ctrl+p"], LISTS, say!("go to the list of projects, or back");
    NextProject "next_project" ["ctrl+j", "ctrl+down"], LISTS, say!("the next project");
    PreviousProject "previous_project" ["ctrl+k", "ctrl+up"], LISTS, say!("the previous project");
    SwitchList "switch_list" ["b"], LISTS, say!("hide or show the list of projects");
    Closed "closed" ["v"], &[Board, Screen::Closed], say!("the closed tasks");
    Usage "usage" ["u"], LISTS, say!("the usage of your plan");
    UpdateNook "update_nook" ["V"], LISTS, say!("update nook, or look for a new version");
    UpdateBase "update_base" ["B"], LISTS, say!("update the base branch here from GitHub");
    Settings "settings" [","], LISTS, say!("the settings and the keys");
    WaitingIssues "waiting_issues" ["A"], &[Board], say!("the issues that wait for you");
    ReadIssues "read_issues" ["S"], &[Board], say!("read the issues now");
    Find "find" ["/", "ctrl+f"], SEARCH, say!("find");
    // Before `new`, which has the same key: this one counts only during a search.
    NextMatch "next_match" ["n"], SEARCH, say!("the next match, during a search");
    PreviousMatch "previous_match" ["N"], SEARCH, say!("the previous match, during a search");
    New "new" ["n"], TASK, say!("a new task");
    Command "command" [":"], TASK, say!("type a command");
    Talk "talk" ["i"], TALKS, say!("talk to an agent or a lead");
    // After `talk`, which they need for their defaults. Those of `terminal` are the same.
    TalkToTask "talk_to_task" ["i t"], &[Board], say!("talk to the agent of the task");
    TalkToProject "talk_to_project" ["i p"], &[Board], say!("talk to the lead of the project");
    TalkToGroup "talk_to_group" ["i g"], &[Board], say!("talk to the lead of the group");
    Terminal "terminal" ["!"], TERMINALS, say!("open a terminal");
    TerminalOfTask "terminal_of_task" ["! t"], &[Board], say!("open a terminal in the worktree of the task");
    TerminalOfProject "terminal_of_project" ["! p"], &[Board], say!("open a terminal in the clone of the project");
    Asked "asked" ["o"], TASK, say!("what the task was asked");
    Page "page" ["O"], TASK, say!("open the pull request or the issue on GitHub");
    IssueFromNote "issue_from_note" ["I"], TASK, say!("open an issue from the note");
    Approve "approve" ["a"], RESULT, say!("approve");
    Reject "reject" ["r"], RESULT, say!("reject");
    Stop "stop" ["s"], TASK, say!("stop the run, or a planned resume");
    Change "change" ["C"], RESULT, say!("change the priority and the earlier tasks");
    Fix "fix" ["f"], RESULT, say!("let the agent fix it");
    Resume "resume" ["t"], RESULT, say!("resume the conversation");
    Retry "retry" ["T"], RESULT, say!("retry in a new conversation");
    Prompt "prompt" ["E"], RESULT, say!("change what the task is asked");
    Update "update" ["U"], RESULT, say!("bring in what the earlier tasks have now");
    Recheck "recheck" ["c"], RESULT, say!("run the gates again");
    PullRequest "pull_request" ["p"], RESULT, say!("open a pull request, or push to it");
    Merge "merge" ["m"], RESULT, say!("merge the pull request");
    HoldMerge "hold_merge" ["M"], RESULT, say!("keep nook from merging by itself, or let it");
    // Also while an agent talks about a task that has one already.
    ClosePullRequest "close_pull_request" ["X"], TASK, say!("close the pull request");
    Drop "drop" ["D"], TASK, say!("drop the task");
    OtherOutput "other_output" ["e"], &[Details], say!("the other output of a log");
    OtherPart "other_part" ["d"], PARTS, say!("the changes, or the terminal again");
    Decided "decided" ["a"], &[Screen::Talk], say!("mark the task as decided, or not");
    Finish "finish" ["f"], &[Screen::Talk], say!("end the conversation");
    Clear "clear" ["c"], &[Lead], say!("clear the conversation");
    CloseTerminal "close_terminal" ["f"], &[Shell], say!("close the terminal");
    AddProject "add_project" ["n"], &[Screen::Projects], say!("add a project");
    EditProject "edit_project" ["e"], &[Screen::Projects], say!("change the name and the group");
    StopProject "stop_project" ["s"], &[Screen::Projects], say!("stop the project, or start it again");
    Fold "fold" ["z"], &[Screen::Projects], say!("fold or unfold the group");
    RemoveProject "remove_project" ["D"], &[Screen::Projects], say!("remove the project or the group");
}

impl KeyAction {
    fn row(self) -> &'static Row {
        &ROWS[self as usize]
    }

    /// The app has buttons and menus for some of them, and shows at once what the terminal UI shows
    /// one after the other.
    #[must_use]
    pub fn is_for(self, interface: Interface) -> bool {
        interface == Interface::Terminal
            || !matches!(
                self,
                Self::Command
                    | Self::IssueFromNote
                    | Self::OtherOutput
                    | Self::OtherPart
                    | Self::EditProject
                    | Self::RemoveProject
            )
    }

    #[must_use]
    pub fn named(verb: &str) -> Option<Self> {
        Self::ALL.iter().copied().find(|it| it.verb() == verb)
    }

    #[must_use]
    pub fn verb(self) -> &'static str {
        self.row().verb
    }

    #[must_use]
    pub fn works(self, screen: Screen) -> bool {
        self.row().on.contains(&screen)
    }

    /// The action that only asks on the board, where this one says for what. The default of this one
    /// is a key after each of that, whichever that has.
    #[must_use]
    pub fn answers(self) -> Option<Self> {
        match self {
            Self::TalkToTask | Self::TalkToProject | Self::TalkToGroup => Some(Self::Talk),
            Self::TerminalOfTask | Self::TerminalOfProject => Some(Self::Terminal),
            _ => None,
        }
    }

    /// Whether another key has to follow it on `screen`.
    #[must_use]
    pub fn asks(self, screen: Screen) -> bool {
        screen == Board && matches!(self, Self::Talk | Self::Terminal)
    }

    /// `of_the_first` are the keys of what this one [answers](Self::answers).
    fn defaults(self, of_the_first: &[Sequence]) -> Vec<Sequence> {
        let keys = self.row().keys.iter();
        let keys = keys.filter_map(|keys| Sequence::read(keys, Reader::Terminal).ok());
        if self.answers().is_none() {
            return keys.collect();
        }
        keys.flat_map(|keys| {
            let after = move |one: &Sequence| Sequence {
                first: one.first,
                ..keys
            };
            of_the_first.iter().map(after)
        })
        .collect()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Code {
    /// A capital letter is one with shift.
    Char(char),
    F(u8),
    Named(&'static str),
}

/// What the app keeps for itself. Most are with cmd, as in every app for the Mac. Nobody can change
/// them, and no action can have one of them, also not as the second key.
#[must_use]
pub fn keys_of_the_app() -> [(&'static str, &'static str); 38] {
    let numbered = || say!("go to the project or group with the number");
    let waiting = || say!("go to what needs you in any project");
    [
        ("cmd+n", say!("a new task")),
        ("cmd+f", say!("find")),
        ("cmd+enter", say!("confirm")),
        ("cmd+0", waiting()),
        ("cmd+1", numbered()),
        ("cmd+2", numbered()),
        ("cmd+3", numbered()),
        ("cmd+4", numbered()),
        ("cmd+5", numbered()),
        ("cmd+6", numbered()),
        ("cmd+7", numbered()),
        ("cmd+8", numbered()),
        ("cmd+9", numbered()),
        ("ctrl+0", waiting()),
        ("ctrl+1", numbered()),
        ("ctrl+2", numbered()),
        ("ctrl+3", numbered()),
        ("ctrl+4", numbered()),
        ("ctrl+5", numbered()),
        ("ctrl+6", numbered()),
        ("ctrl+7", numbered()),
        ("ctrl+8", numbered()),
        ("ctrl+9", numbered()),
        ("esc", say!("go back, or close what is in front")),
        ("cmd+,", say!("the settings")),
        ("cmd+w", say!("close the window")),
        ("cmd+m", say!("minimize the window")),
        ("ctrl+cmd+f", say!("full screen, or back")),
        ("cmd+h", say!("hide nook")),
        ("alt+cmd+h", say!("hide the other apps")),
        ("cmd+q", say!("quit nook")),
        ("cmd+z", say!("undo")),
        ("cmd+Z", say!("redo")),
        ("cmd+x", say!("cut")),
        ("cmd+c", say!("copy")),
        ("cmd+v", say!("paste")),
        ("cmd+a", say!("select all")),
        ("ctrl+cmd+space", say!("emoji and symbols")),
    ]
}

/// What a key does in a window of the app as long as the person gives it to no action there.
pub(super) fn besides(window: Window) -> Vec<(Key, &'static str)> {
    let pages = || {
        [
            ("pagedown", say!("one page down")),
            ("pageup", say!("one page up")),
        ]
    };
    let all: Vec<_> = match window {
        Window::Board | Window::Closed | Window::Talk | Window::Lead | Window::Terminal => {
            pages().to_vec()
        }
        Window::Details => { pages().into_iter() }
            .chain([
                ("w", say!("the review, or all details")),
                ("W", say!("lines, or side by side")),
            ])
            .collect(),
        Window::Projects => Vec::new(),
    };
    let all = all.into_iter();
    all.filter_map(|(key, does)| Some((parse(key, Reader::App).ok()?, does)))
        .collect()
}

/// Apart from `space` and `f1` to `f12`.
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
    /// Only in the app.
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

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Reader {
    Terminal,
    App,
}

impl Reader {
    pub(super) fn of(of: For) -> Self {
        match of {
            For::Only(Interface::App) => Self::App,
            For::Only(Interface::Terminal) | For::Both => Self::Terminal,
        }
    }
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
    let unknown = || {
        say!(
            "`{text}` is no key, expected one such as a, ctrl+a, enter, or f5",
            text,
        )
    };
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
            "cmd" if reader == Reader::App => key.cmd = true,
            "cmd" => return Err(say!("`{text}`: a terminal never sends cmd", text)),
            _ => return Err(unknown()),
        }
        rest = after;
    }
    key.code = code(rest).ok_or_else(unknown)?;
    if let Code::Char(char) = key.code
        && key.shift
    {
        if !char.is_ascii_alphabetic() {
            return Err(say!("`{text}`: write the character that shift makes", text));
        }
        key.code = Code::Char(char.to_ascii_uppercase());
        key.shift = false;
    }
    if reader == Reader::App {
        let written = key.to_string();
        let mut of_the_app = keys_of_the_app().into_iter();
        if let Some((_, does)) = of_the_app.find(|(keys, _)| *keys == written) {
            return Err(say!(
                "the app keeps {written} for itself: {does}",
                written,
                does
            ));
        }
    }
    if reader == Reader::Terminal {
        sent_apart(key).map_err(|why| format!("`{text}`: {why}"))?;
    }
    Ok(key)
}

/// Whether a terminal sends `key` as itself and nook does not keep it, or why not.
fn sent_apart(key: Key) -> Result<(), String> {
    let same = |other| Err(say!("a terminal sends the same for it and {other}", other));
    match (key.ctrl, key.alt, key.shift, key.code) {
        (false, false, false, Code::Named("esc")) => {
            Err(say!("esc always goes back, and cannot be changed").to_owned())
        }
        (true, false, false, Code::Char('c')) => {
            Err(say!("ctrl+c twice always leaves nook, and cannot be changed").to_owned())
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
        _ => Err(say!("not every terminal sends it as a key of its own").to_owned()),
    }
}

/// Whether macOS takes the key for itself, unless a person changes that in its settings.
fn is_kept_by_macos(key: Key) -> bool {
    key.ctrl && matches!(key.code, Code::Named("up" | "down" | "left" | "right"))
}

pub(super) fn as_written(keys: &[Sequence]) -> String {
    let quoted = |keys: &Sequence| toml::Value::from(keys.to_string()).to_string();
    let all: Vec<_> = keys.iter().map(quoted).collect();
    match all.as_slice() {
        [key] => key.clone(),
        _ => format!("[{}]", all.join(", ")),
    }
}

#[derive(Debug)]
struct Line {
    window: Window,
    action: KeyAction,
    keys: Vec<Sequence>,
    at: usize,
    of: For,
}

/// Each problem has its place in the file.
#[derive(Debug, Default)]
pub(super) struct Found {
    lines: Vec<Line>,
    pub(super) problems: Vec<(usize, String)>,
}

impl Found {
    /// `name` is the one in the file, such as `tui.keys`.
    pub(super) fn add(&mut self, of: For, name: &str, at: usize, value: &DeValue<'_>) {
        let Some(windows) = value.as_table() else {
            let found = value.type_str();
            let what = format!("{name}: {}", no_table(found));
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
                (Some(_), None) => no_table(value.type_str()),
                (None, _) => unknown(&Window::ALL.map(Window::name)),
            };
            self.problems.push((at, format!("{name}: {why}")));
        }
    }

    fn add_actions(&mut self, of: For, window: Window, name: &str, actions: &DeTable<'_>) {
        for (verb, value) in actions {
            let (at, verb) = (verb.span().start, verb.get_ref());
            let action = match KeyAction::named(verb) {
                Some(action) if window.has(action) => Ok(action),
                Some(_) => Err(say!("it does nothing {place}", place = window)),
                None => Err(say!("unknown name. `nook ui` lists all of them").to_owned()),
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

/// Whatever other lines there are.
pub(super) fn can_have(window: Window, action: KeyAction, keys: &[Sequence]) -> Result<(), String> {
    let two = keys.iter().find(|keys| keys.then.is_some());
    if let Some(two) = two
        && window == Window::Board
        && action.asks(Board)
    {
        let why = say!("it needs a single key here, because on the board another one follows it");
        return Err(format!("`{two}`: {why}"));
    }
    let mut pairs = { keys.iter() }.flat_map(|one| keys.iter().map(move |other| (one, other)));
    match pairs.find(|(one, other)| one != other && one.begins(**other)) {
        Some((one, other)) => Err(say!(
            "{other} begins with {one}, which does it already",
            other,
            one,
        )),
        None => Ok(()),
    }
}

fn keys_in(value: &Spanned<DeValue<'_>>, of: For) -> Result<Vec<Sequence>, String> {
    let reader = Reader::of(of);
    let one = |value: &DeValue<'_>| {
        let found = value.type_str();
        let expected = || say!("expected a key or a list of keys, found {found}", found);
        Sequence::read(value.as_str().ok_or_else(expected)?, reader)
    };
    let value = value.get_ref();
    let keys = match value.as_array() {
        Some(all) => all.iter().map(|it| one(it.get_ref())).collect(),
        None => one(value).map(|key| vec![key]),
    }?;
    of_use(&keys).map(|()| keys)
}

fn of_use(keys: &[Sequence]) -> Result<(), String> {
    if !keys.is_empty() && keys.iter().all(Sequence::is_kept_by_macos) {
        let keys = as_written(keys);
        let why = say!("macOS keeps it for itself, so the action needs another key too");
        return Err(format!("{keys}: {why}"));
    }
    Ok(())
}

/// For keys that somebody has pressed, and not written.
pub(super) fn usable(keys: &[Sequence], reader: Reader) -> Result<(), String> {
    for key in keys {
        Sequence::read(&key.to_string(), reader)?;
    }
    of_use(keys)
}

#[cfg(test)]
mod tests;
