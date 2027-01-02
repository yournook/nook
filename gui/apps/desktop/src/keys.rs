//! The keys, which are those of the terminal UI as far as both have the same, and the menu of the
//! system.

use std::rc::Rc;

use gpui::{
    Action, App, KeyBinding, KeyBindingContextPredicate, Menu, MenuItem, OsAction, actions,
};
use nook_app_model::action::Do;
use nook_app_model::nook_client::ui_settings::{self, KeyAction, Window};
use nook_words::say;

use crate::ui::{field, lines, terminal};
use in_app::context;
pub use in_app::{does, window_of};
pub use names::key_of;
use names::of_gpui;

mod in_app;
mod names;

actions!(
    nook,
    [
        Left,
        Down,
        Up,
        Right,
        First,
        Last,
        PageDown,
        PageUp,
        OpenTask,
        NextWaiting,
        PreviousWaiting,
        NextProject,
        PreviousProject,
        SwitchPlaces,
        SwitchSidebar,
        Leave,
        AddProject,
        StopProject,
        UpdateBase,
        Fold,
        GoToBoard,
        NextReason,
        PreviousReason,
        NewTask,
        Find,
        GoToFound,
        NextFound,
        PreviousFound,
        ShowUsage,
        ShowClosed,
        ShowIssues,
        ShowDevices,
        ShowLead,
        TalkToProject,
        TalkToGroup,
        ShowSettings,
        ReadIssue,
        OpenOnGitHub,
        ChangeView,
        ShowMenu,
        LookForVersion,
        ShowHelp,
        Close,
        Confirm,
        NextPart,
        PreviousPart,
        Quit,
        Hide,
        HideOthers,
        Minimize,
        ToggleFullScreen,
        CloseWindow,
        ChangeSides,
        Decided,
        Finish,
        Clear,
        OpenTerminalOfTask,
        OpenTerminalOfProject,
        CloseTerminal,
        ForOneOrBoth,
        OneMoreKey,
        ToDefault
    ]
);

/// Does this about the chosen task, or asks first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Action)]
#[action(namespace = nook, no_json)]
pub struct Act(pub Do);

/// Goes to the place with the number that this digit is a part of.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Action)]
#[action(namespace = nook, no_json)]
pub struct Number(pub char);

/// What stands under one heading in the help.
pub struct Keys {
    pub about: &'static str,
    /// The keys, and what they do.
    pub rows: Vec<(String, &'static str)>,
}

/// With the keys in use. What has none is left out.
#[must_use]
pub fn help(keys: &ui_settings::Keys) -> [Keys; 5] {
    use KeyAction as Key;
    let of = |window: Window, actions: &[KeyAction], does: &'static str| {
        let keys = keys.on(window);
        let first = actions.iter().filter_map(|it| keys.of(*it).first());
        let first: Vec<_> = first.map(ToString::to_string).collect();
        (first.join(", "), does)
    };
    let board = |actions: &[KeyAction], does| of(Window::Board, actions, does);
    let task = |actions: &[KeyAction], does| of(Window::Details, actions, does);
    let places = |actions: &[KeyAction], does| of(Window::Projects, actions, does);
    let always = |keys: &str, does: &'static str| (keys.to_owned(), does);
    let besides = keys.on(Window::Details).besides();
    // As long as the person gives the key to nothing else.
    let beside = |keys: &'static str, does: &'static str| {
        let mut besides = besides.iter();
        let is_there = besides.any(|(key, _)| key.to_string() == keys);
        (
            if is_there {
                keys.to_owned()
            } else {
                String::new()
            },
            does,
        )
    };
    let all = [
        Keys {
            about: say!("Go around"),
            rows: vec![
                board(
                    &[Key::Left, Key::Down, Key::Up, Key::Right],
                    say!("Move between tasks"),
                ),
                board(
                    &[Key::First, Key::Last],
                    say!("First and last task of a column"),
                ),
                board(&[Key::Open], say!("Open the task")),
                board(
                    &[Key::NextNeeding, Key::PreviousNeeding],
                    say!("Next and previous task that needs you"),
                ),
                board(&[Key::Find], say!("Find a task by its title")),
                board(
                    &[Key::NextMatch, Key::PreviousMatch],
                    say!("Next and previous one that was found"),
                ),
                always("esc", say!("Close what is in front")),
            ],
        },
        Keys {
            about: say!("Go to a project"),
            rows: vec![
                always(
                    say!("cmd+1 to cmd+9"),
                    say!("The one with this number, also with ctrl"),
                ),
                always("cmd+0", say!("Needs you")),
                always(say!("hold cmd or ctrl"), say!("Show the numbers")),
                board(
                    &[Key::NextProject, Key::PreviousProject],
                    say!("Next and previous project"),
                ),
                board(&[Key::Projects], say!("Choose in the sidebar, or go back")),
                places(&[Key::Down, Key::Up], say!("Choose one there")),
                places(&[Key::Open], say!("Go from there to its board")),
                places(&[Key::Left], say!("Go back to the one from before")),
                board(&[Key::SwitchList], say!("Hide or show the sidebar")),
                board(&[Key::UpdateBase], say!("Update the base branch")),
            ],
        },
        Keys {
            about: say!("Decide about a task"),
            rows: vec![
                board(&[Key::Approve], say!("Approve")),
                board(&[Key::Reject], say!("Reject")),
                board(&[Key::Fix], say!("Fix")),
                board(&[Key::Resume], say!("Resume")),
                board(&[Key::Retry], say!("Retry")),
                board(&[Key::Recheck], say!("Check again")),
                board(&[Key::Stop], say!("Stop")),
                board(&[Key::Drop], say!("Drop")),
                board(
                    &[Key::TalkToTask, Key::TalkToProject],
                    say!("Talk to the agent, or to the lead"),
                ),
                board(
                    &[Key::TerminalOfTask, Key::TerminalOfProject],
                    say!("Open your terminal there"),
                ),
                board(&[Key::PullRequest], say!("Pull request")),
                board(&[Key::Merge], say!("Merge")),
                board(&[Key::Change], say!("Change")),
            ],
        },
        Keys {
            about: say!("In a task"),
            rows: vec![
                task(
                    &[Key::NextMatch, Key::PreviousMatch],
                    say!("Next and previous reason"),
                ),
                beside("w", say!("Review or all details")),
                beside("W", say!("Lines or side by side")),
                task(&[Key::Asked], say!("Read the issue")),
                task(&[Key::Page], say!("Open on GitHub")),
            ],
        },
        Keys {
            about: say!("Open"),
            rows: vec![
                board(&[Key::New], say!("New task")),
                board(&[Key::ReadIssues], say!("Issues")),
                board(&[Key::Closed], say!("Closed tasks")),
                board(&[Key::Usage], say!("Usage")),
                board(&[Key::Settings], say!("Settings", as "of nook")),
                board(&[Key::Menu], say!("Menu")),
                board(&[Key::Help], say!("This help")),
            ],
        },
    ];
    all.map(|mut part| {
        part.rows.retain(|(keys, _)| !keys.is_empty());
        part
    })
}

/// Alone, they are for the sidebar.
const DIGITS: [(char, [&str; 3]); 10] = [
    ('0', ["0", "cmd-0", "ctrl-0"]),
    ('1', ["1", "cmd-1", "ctrl-1"]),
    ('2', ["2", "cmd-2", "ctrl-2"]),
    ('3', ["3", "cmd-3", "ctrl-3"]),
    ('4', ["4", "cmd-4", "ctrl-4"]),
    ('5', ["5", "cmd-5", "ctrl-5"]),
    ('6', ["6", "cmd-6", "ctrl-6"]),
    ('7', ["7", "cmd-7", "ctrl-7"]),
    ('8', ["8", "cmd-8", "ctrl-8"]),
    ('9', ["9", "cmd-9", "ctrl-9"]),
];

/// What the sidebar has too while it has the keys, because it is beside the board.
const ALSO_IN_PLACES: [KeyAction; 4] = [
    KeyAction::Find,
    KeyAction::Closed,
    KeyAction::ReadIssues,
    KeyAction::WaitingIssues,
];

/// What is in front closes with a key of its own only in these.
const DIALOG: &str = "Layer && !Terminal && !Field && !Task && !Closed && !Talk && !Lead \
                      && !Shell";

/// In the place of those from before. Of two that count in the same place, the later one goes first.
pub fn bind(keys: &ui_settings::Keys, cx: &mut App) {
    cx.clear_key_bindings();
    let mut all: Vec<KeyBinding> = Vec::new();
    let mut add = |keys: &str, does: Box<dyn Action>, place: &str| {
        let place = KeyBindingContextPredicate::parse(place).ok().map(Rc::new);
        // The settings have read each name, and a test binds every one of them.
        all.extend(KeyBinding::load(keys, does, place, false, None, cx));
    };
    for window in Window::ALL {
        for (key, _) in keys.on(window).besides() {
            if let Some(does) = in_app::does_besides(key) {
                let place = format!("{} && !Field && !Terminal", context(window));
                add(&of_gpui(key.into()), does, &place);
            }
        }
    }
    for action in ALSO_IN_PLACES {
        for keys in keys.on(Window::Board).of(action) {
            if let Some(does) = does(action, Window::Board) {
                add(&of_gpui(*keys), does, context(Window::Projects));
            }
        }
    }
    for window in Window::ALL {
        let keys = keys.on(window);
        // If two have the same key, the first one in the table counts.
        for &action in KeyAction::ALL.iter().rev() {
            for keys in keys.of(action) {
                if let Some(does) = does(action, window) {
                    add(&of_gpui(*keys), does, context(window));
                }
            }
        }
    }
    cx.bind_keys(all);
    cx.bind_keys(fixed());
    cx.bind_keys(field::bindings());
    // After those of every field, so that they go before them.
    cx.bind_keys([KeyBinding::new("down", GoToFound, Some("Find > Field"))]);
    let on_board = keys.on(Window::Board);
    let to_places = { on_board.of(KeyAction::Projects).iter() }
        // The others write something.
        .filter(|keys| keys.then.is_none() && (keys.first.ctrl || keys.first.cmd));
    let to_places = to_places.filter_map(|keys| {
        let place = KeyBindingContextPredicate::parse("Find > Field").ok()?;
        let (does, place) = (Box::new(SwitchPlaces), Some(Rc::new(place)));
        KeyBinding::load(&of_gpui(*keys), does, place, false, None, cx).ok()
    });
    cx.bind_keys(to_places.collect::<Vec<_>>());
    cx.bind_keys(lines::bindings());
    cx.bind_keys(terminal::bindings());
}

/// Nobody can change these.
fn fixed() -> Vec<KeyBinding> {
    const LIST: Option<&str> = Some("List && !Field");
    let mut all = vec![
        KeyBinding::new("j", Down, LIST),
        KeyBinding::new("down", Down, LIST),
        KeyBinding::new("k", Up, LIST),
        KeyBinding::new("up", Up, LIST),
        KeyBinding::new("g", First, LIST),
        KeyBinding::new("home", First, LIST),
        KeyBinding::new("shift-g", Last, LIST),
        KeyBinding::new("end", Last, LIST),
        KeyBinding::new("enter", Confirm, LIST),
        KeyBinding::new("escape", Close, Some("Layer && !Terminal")),
        // Empties the search first.
        KeyBinding::new("escape", Close, Some("Board")),
        KeyBinding::new("q", Close, Some(DIALOG)),
        KeyBinding::new("cmd-enter", Confirm, Some("Layer && !Terminal")),
        KeyBinding::new("enter", Confirm, Some("Dialog && !Field")),
        KeyBinding::new("tab", NextPart, Some("Dialog")),
        KeyBinding::new("shift-tab", PreviousPart, Some("Dialog")),
        KeyBinding::new("right", NextPart, Some("Dialog && !Field")),
        KeyBinding::new("left", PreviousPart, Some("Dialog && !Field")),
        KeyBinding::new("cmd-n", NewTask, None),
        KeyBinding::new("cmd-f", Find, Some("Board")),
        KeyBinding::new("cmd-f", Find, Some("Settings")),
        KeyBinding::new("ctrl-f", Find, Some("Settings && !Field")),
        KeyBinding::new("/", Find, Some("Settings && !Field")),
        KeyBinding::new("pagedown", PageDown, Some("Settings && !Field")),
        KeyBinding::new("pageup", PageUp, Some("Settings && !Field")),
        KeyBinding::new("ctrl-d", PageDown, Some("Settings && !Field")),
        KeyBinding::new("ctrl-u", PageUp, Some("Settings && !Field")),
        KeyBinding::new("l", NextPart, Some("Settings && !Field")),
        KeyBinding::new("h", PreviousPart, Some("Settings && !Field")),
        KeyBinding::new("space", Confirm, Some("Settings && !Field")),
        KeyBinding::new("o", ForOneOrBoth, Some("Settings && !Field")),
        KeyBinding::new("+", OneMoreKey, Some("Settings && !Field")),
        KeyBinding::new("d", ToDefault, Some("Settings && !Field")),
        KeyBinding::new("cmd-,", ShowSettings, None),
        KeyBinding::new("cmd-w", CloseWindow, None),
        KeyBinding::new("cmd-m", Minimize, None),
        KeyBinding::new("cmd-h", Hide, None),
        KeyBinding::new("alt-cmd-h", HideOthers, None),
        KeyBinding::new("ctrl-cmd-f", ToggleFullScreen, None),
        KeyBinding::new("cmd-q", Quit, None),
    ];
    for (digit, [alone, cmd, ctrl]) in DIGITS {
        all.extend([
            KeyBinding::new(alone, Number(digit), Some("Places")),
            KeyBinding::new(cmd, Number(digit), Some("Board")),
            KeyBinding::new(ctrl, Number(digit), Some("Board")),
        ]);
    }
    all
}

/// In the language of now.
pub fn set_menus(cx: &App) {
    cx.set_menus([
        Menu::new("nook").items([
            MenuItem::action(say!("Settings…"), ShowSettings),
            MenuItem::separator(),
            MenuItem::action(say!("Devices"), ShowDevices),
            MenuItem::action(say!("Usage"), ShowUsage),
            MenuItem::separator(),
            MenuItem::action(say!("Hide nook"), Hide),
            MenuItem::action(say!("Hide Others"), HideOthers),
            MenuItem::separator(),
            MenuItem::action(say!("Quit nook"), Quit),
        ]),
        Menu::new(say!("Task")).items([
            MenuItem::action(say!("New Task"), NewTask),
            MenuItem::action(say!("Issues"), ShowIssues),
            MenuItem::action(say!("Closed Tasks"), ShowClosed),
            MenuItem::separator(),
            MenuItem::action(say!("Next That Needs You"), NextWaiting),
            MenuItem::action(say!("Previous That Needs You"), PreviousWaiting),
            MenuItem::separator(),
            MenuItem::action(say!("Close Window"), CloseWindow),
        ]),
        Menu::new(say!("Edit")).items([
            MenuItem::os_action(say!("Undo"), field::Undo, OsAction::Undo),
            MenuItem::os_action(say!("Redo"), field::Redo, OsAction::Redo),
            MenuItem::separator(),
            MenuItem::os_action(say!("Cut"), field::Cut, OsAction::Cut),
            MenuItem::os_action(say!("Copy"), field::Copy, OsAction::Copy),
            MenuItem::os_action(say!("Paste"), field::Paste, OsAction::Paste),
            MenuItem::os_action(say!("Select All"), field::SelectAll, OsAction::SelectAll),
        ]),
        Menu::new(say!("Window")).items([
            MenuItem::action(say!("Minimize"), Minimize),
            MenuItem::action(say!("Enter Full Screen"), ToggleFullScreen),
        ]),
        Menu::new(say!("Help")).items([MenuItem::action(say!("Words, Marks, and Keys"), ShowHelp)]),
    ]);
    cx.set_dock_menu(vec![MenuItem::action(say!("New Task"), NewTask)]);
}

#[cfg(test)]
mod tests;
