//! Which keys are in use in each window, from the lines of the file and the defaults.

use std::fmt;
use std::sync::Arc;

use super::{EVERYWHERE, Found, Key, KeyAction, Line, Of, Screen, Sequence, as_written};
use crate::ui_settings::Source;

/// What has a table of keys in the file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Window {
    /// Its table is also the one for all windows, where that of a window wins.
    Board,
    Details,
    Closed,
    Talk,
    Lead,
    Projects,
}

impl Window {
    pub const ALL: [Self; 6] = [
        Self::Board,
        Self::Details,
        Self::Closed,
        Self::Talk,
        Self::Lead,
        Self::Projects,
    ];

    /// What the file calls it, after `keys.`.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Board => "board",
            Self::Details => "details",
            Self::Closed => "closed",
            Self::Talk => "talk",
            Self::Lead => "lead",
            Self::Projects => "projects",
        }
    }

    /// Where a line of its table counts.
    fn screens(self) -> &'static [Screen] {
        match self {
            Self::Board => EVERYWHERE,
            Self::Details => &[Screen::Details],
            Self::Closed => &[Screen::Closed],
            Self::Talk => &[Screen::Talk, Screen::Ended],
            Self::Lead => &[Screen::Lead],
            Self::Projects => &[Screen::Projects],
        }
    }

    /// Whether its table can have a line about `action`.
    #[must_use]
    pub fn has(self, action: KeyAction) -> bool {
        self.screens().iter().any(|&screen| action.works(screen))
    }

    /// Whether two actions cannot have these keys where a line of its table counts, because they
    /// are the same or one begins the other.
    fn keeps_apart(self, one: (KeyAction, Sequence), other: (KeyAction, Sequence)) -> bool {
        let shorter = match (one.1.begins(other.1), other.1.begins(one.1)) {
            (true, true) => None,
            (true, false) => Some(one.0),
            (false, true) => Some(other.0),
            (false, false) => return false,
        };
        let turns = [KeyAction::New, KeyAction::NextMatch];
        let takes_turns = shorter.is_none() && turns.contains(&one.0) && turns.contains(&other.0);
        // There, `talk` only waits for the next key.
        let waits = |screen| (shorter, screen) == (Some(KeyAction::Talk), Screen::Board);
        let mut screens = self.screens().iter();
        one.0 != other.0
            && !takes_turns
            && screens.any(|&on| one.0.works(on) && other.0.works(on) && !waits(on))
    }
}

/// Where it is, such as "on the board".
impl fmt::Display for Window {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.screens()[0].fmt(f)
    }
}

impl Screen {
    #[must_use]
    pub fn window(self) -> Window {
        match self {
            Self::Board => Window::Board,
            Self::Details => Window::Details,
            Self::Closed => Window::Closed,
            Self::Talk | Self::Ended => Window::Talk,
            Self::Lead => Window::Lead,
            Self::Projects => Window::Projects,
        }
    }
}

impl KeyAction {
    /// The windows in which it does something.
    #[must_use]
    pub fn windows(self) -> Vec<Window> {
        let on = self.row().on;
        let is_there = |window: &Window| on.iter().any(|screen| screen.window() == *window);
        Window::ALL.into_iter().filter(is_there).collect()
    }

    /// The window whose table is the one to change it in: its own if it has only one, and else
    /// that for all.
    fn home(self) -> Window {
        match self.windows()[..] {
            [only] => only,
            _ => Window::Board,
        }
    }
}

/// An action in the table of a window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyName {
    pub window: Window,
    pub action: KeyAction,
}

impl From<KeyAction> for KeyName {
    fn from(action: KeyAction) -> Self {
        let window = action.home();
        Self { window, action }
    }
}

/// As the file has it.
impl fmt::Display for KeyName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "keys.{}.{}", self.window.name(), self.action.verb())
    }
}

impl Line {
    fn name(&self) -> KeyName {
        KeyName {
            window: self.window,
            action: self.action,
        }
    }

    /// Which of its keys `action` cannot have `keys` beside in `window`.
    fn taking(&self, window: Window, action: KeyAction, keys: Sequence) -> Option<Sequence> {
        let mut own = self.keys.iter().copied();
        own.find(|own| window.keeps_apart((self.action, *own), (action, keys)))
    }
}

/// The keys of an action, and where they come from.
type Used = (Vec<Sequence>, Source);

/// An action that has no default key of use in a window, because a line took it.
#[derive(PartialEq)]
struct Lost {
    action: KeyAction,
    /// Where that line is.
    at: usize,
    what: String,
}

impl Found {
    /// Which keys are in use then. A line that clashes with one before it is left out, and what
    /// has no line keeps those of its defaults that no line took.
    pub(in crate::ui_settings) fn settle(&mut self, line_of: impl Fn(usize) -> usize) -> Keys {
        let mut lines = std::mem::take(&mut self.lines);
        lines.retain(|line| line.of != Of::Gui);
        // In a window, a line of its own table comes before one for all.
        lines.sort_by_key(|line| (line.of, line.window == Window::Board, line.at));
        let (for_all, own): (Vec<&Line>, Vec<&Line>) =
            lines.iter().partition(|line| line.window == Window::Board);
        let for_all = self.without_clashes(Window::Board, &for_all, &line_of);
        let mut lost = Vec::new();
        let in_window = Window::ALL.map(|window| {
            let mut here = own.clone();
            here.retain(|line| line.window == window);
            here.extend(for_all.iter().filter(|line| window.has(line.action)));
            here.sort_by_key(|line| (line.of, line.window == Window::Board, line.at));
            self.without_clashes(window, &here, &line_of)
        });
        // Its own tables can say something else in each window that has the action.
        let counts = |line: &Line| {
            let mut windows = line.action.windows().into_iter();
            windows.any(|window| in_window[window as usize].iter().any(|it| it.at == line.at))
        };
        let mut on = Window::ALL.map(|window| {
            let here = &in_window[window as usize];
            let mut used: Vec<Used> = Vec::new();
            for &action in KeyAction::ALL {
                if let Some(line) = here.iter().find(|line| line.action == action) {
                    used.push((line.keys.clone(), Source::File(line_of(line.at))));
                    continue;
                }
                let takes = |line: &&'_ Line, window, keys| {
                    line.taking(window, action, keys)
                        .map(|own| (own, line.at, line.name()))
                };
                // A key for all windows is gone in each, also where its action does nothing.
                let taken_by = |keys: Sequence| {
                    let elsewhere = for_all.iter().filter(|line| !window.has(line.action));
                    let mut elsewhere = elsewhere.filter(|line| counts(line));
                    let mut here = here.iter().filter(|line| counts(line));
                    here.find_map(|line| takes(line, window, keys))
                        .or_else(|| elsewhere.find_map(|line| takes(line, Window::Board, keys)))
                };
                // If a line took the default of `talk`, two keys that begin with it can still be free.
                let of_talk = match used.get(KeyAction::Talk as usize) {
                    Some((keys, Source::File(_))) => keys.clone(),
                    _ => KeyAction::Talk.defaults(&[]),
                };
                let defaults = action.defaults(&of_talk);
                let (free, gone) = without_the_taken(action, &defaults, taken_by);
                if let Some((at, what)) = gone.filter(|_| action.windows().contains(&window)) {
                    lost.push((window, Lost { action, at, what }));
                }
                used.push((free, Source::Default));
            }
            used
        });
        for (window, it) in &lost {
            let same = lost.iter().filter(|(_, other)| other == it).count();
            let what = if same == it.action.windows().len() {
                it.what.clone()
            } else {
                format!("{} {window}", it.what)
            };
            self.say(it.at, what);
        }
        for &action in KeyAction::ALL {
            let of_home = on[action.home() as usize][action as usize].clone();
            for window in Window::ALL {
                if !action.windows().contains(&window) {
                    on[window as usize][action as usize] = of_home.clone();
                }
            }
        }
        Keys {
            on: Arc::new(on),
            here: Window::Board,
        }
    }

    /// Says something about the line at `at`, unless that was said already.
    fn say(&mut self, at: usize, what: String) {
        let problem = (at, what);
        if !self.problems.contains(&problem) {
            self.problems.push(problem);
        }
    }

    /// Those of `lines` that can be used beside each other in `window`, of which the first count.
    fn without_clashes<'a>(
        &mut self,
        window: Window,
        lines: &[&'a Line],
        line_of: impl Fn(usize) -> usize,
    ) -> Vec<&'a Line> {
        let mut taken: Vec<&Line> = Vec::new();
        for &line in lines {
            if taken.iter().any(|other| other.action == line.action) {
                continue;
            }
            let Some(why) = clash(window, line, &taken, &line_of) else {
                taken.push(line);
                continue;
            };
            let what = format!("{}: {why}", line.name());
            let what = if line.window == window {
                what
            } else {
                format!("{what}, so it does not count {window}")
            };
            self.say(line.at, what);
        }
        taken
    }
}

/// Those of the `defaults` of `action` that no line has, where `taken_by` gives the keys of such a
/// line, its place in the file, and its name. If none is left that is of use, also what to say about
/// the line at which place.
fn without_the_taken(
    action: KeyAction,
    defaults: &[Sequence],
    taken_by: impl Fn(Sequence) -> Option<(Sequence, usize, KeyName)>,
) -> (Vec<Sequence>, Option<(usize, String)>) {
    let free = defaults.iter().copied();
    let free: Vec<_> = free.filter(|keys| taken_by(*keys).is_none()).collect();
    let lost = defaults.iter().find_map(|keys| taken_by(*keys));
    // One that macOS keeps is of no use alone, as in a line.
    let lost = lost.filter(|_| free.iter().all(Sequence::is_kept_by_macos));
    let said = lost.map(|(keys, at, by)| {
        let has = if free.is_empty() {
            "no key".to_owned()
        } else {
            let left = as_written(&free);
            format!("only {left}, which macOS keeps for itself")
        };
        let name = KeyName::from(action);
        (at, format!("{by}: it has {keys} now, so {name} has {has}"))
    });
    (free, said)
}

/// Why `line` cannot be used in `window` beside those `taken` before it.
fn clash(
    window: Window,
    line: &Line,
    taken: &[&Line],
    line_of: impl Fn(usize) -> usize,
) -> Option<String> {
    line.keys.iter().find_map(|&keys| {
        let mut screens = window.screens().iter();
        let first = keys.first;
        let is_fixed =
            |screen: &&Screen| line.action.works(**screen) && screen.has_for_itself(first);
        if let Some(screen) = screens.find(is_fixed) {
            return Some(format!("{first} does something else {screen}"));
        }
        let mut others = taken.iter();
        let (other, its) =
            others.find_map(|it| Some((it, it.taking(window, line.action, keys)?)))?;
        let of = format!("of {} in line {}", other.name(), line_of(other.at));
        Some(match (its.begins(keys), keys.begins(its)) {
            (true, true) => format!("{keys} is the key {of}"),
            (true, false) => format!("{keys} begins with {its}, the key {of}"),
            _ => format!("{keys} is where {its} begins, the keys {of}"),
        })
    })
}

/// The keys in use, as one window has them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Keys {
    /// Of each window in the order of [`Window::ALL`], and there in that of [`KeyAction::ALL`].
    /// What does nothing in a window has the keys of its home there.
    on: Arc<[Vec<Used>; Window::ALL.len()]>,
    here: Window,
}

/// Those of the board.
impl Default for Keys {
    fn default() -> Self {
        Found::default().settle(|at| at)
    }
}

impl Keys {
    /// The same as `window` has them.
    #[must_use]
    pub fn on(&self, window: Window) -> Self {
        Self {
            on: Arc::clone(&self.on),
            here: window,
        }
    }

    /// The window whose keys [`Self::of`] says.
    #[must_use]
    pub fn window(&self) -> Window {
        self.here
    }

    #[must_use]
    pub fn of(&self, action: KeyAction) -> &[Sequence] {
        &self.used(self.here, action).0
    }

    fn used(&self, window: Window, action: KeyAction) -> &Used {
        &self.on[window as usize][action as usize]
    }

    /// Whether `name` needs a row of its own, because it differs from what counts for all windows.
    fn differs(&self, name: KeyName) -> bool {
        let home = name.action.home();
        name.window == home || self.used(name.window, name.action) != self.used(home, name.action)
    }

    /// Every action in every window, each with that of its home first.
    fn names() -> impl Iterator<Item = KeyName> {
        KeyAction::ALL.iter().flat_map(|&action| {
            let home = KeyName::from(action);
            let mut windows = action.windows();
            windows.retain(|&window| window != home.window);
            let others = windows.into_iter();
            std::iter::once(home).chain(others.map(move |window| KeyName { window, action }))
        })
    }

    /// Every action with its keys as the file would have them, and where they come from. After the
    /// one for all windows are those of the windows that have others.
    pub fn all(&self) -> impl Iterator<Item = (KeyName, String, Source)> {
        let names = Self::names().filter(|name| self.differs(*name));
        names.map(|name| {
            let (keys, source) = self.used(name.window, name.action);
            (name, as_written(keys), *source)
        })
    }

    /// What can be pressed on `screen`, where something is searched for if `searches`.
    fn pressed(
        &self,
        screen: Screen,
        searches: bool,
    ) -> impl Iterator<Item = (Sequence, KeyAction)> {
        let all = KeyAction::ALL.iter().copied();
        let all = all.filter(move |&action| {
            action.works(screen) && (action != KeyAction::NextMatch || searches)
        });
        all.flat_map(move |action| {
            let keys = self.used(screen.window(), action).0.iter();
            keys.map(move |keys| (*keys, action))
        })
    }

    /// What `key` alone does on `screen`, where something is searched for if `searches`.
    #[must_use]
    pub fn action(&self, screen: Screen, key: Key, searches: bool) -> Option<KeyAction> {
        let mut all = self.pressed(screen, searches);
        all.find(|(keys, _)| *keys == key.into())
            .map(|(_, action)| action)
    }

    /// What can follow `first` on `screen`, each with what it does then. Nothing can, if that is
    /// not the beginning of two keys there.
    #[must_use]
    pub fn after(&self, screen: Screen, first: Key, searches: bool) -> Vec<(Key, KeyAction)> {
        let mut found: Vec<(Key, KeyAction)> = Vec::new();
        for (keys, action) in self.pressed(screen, searches) {
            if let Some(then) = keys.then.filter(|_| keys.first == first)
                && found.iter().all(|(key, _)| *key != then)
            {
                found.push((then, action));
            }
        }
        found
    }

    /// The actions that have other keys in `now`, with those.
    pub(in crate::ui_settings) fn changed(&self, now: &Self) -> Vec<(KeyName, String)> {
        let keys = |keys: &Self, name: KeyName| as_written(&keys.used(name.window, name.action).0);
        Self::names()
            .filter(|&name| self.differs(name) || now.differs(name))
            .filter(|&name| keys(self, name) != keys(now, name))
            .map(|name| (name, keys(now, name)))
            .collect()
    }

    pub(in crate::ui_settings) fn use_the_file(&self) -> bool {
        let mut used = self.on.iter().flatten();
        used.any(|(_, source)| matches!(source, Source::File(_)))
    }
}
