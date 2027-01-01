//! The keys, which are those of the terminal UI, and the menu of the system.

use gpui::{Action, App, KeyBinding, Menu, MenuItem, OsAction, actions};
use nook_app_model::action::Do;

use crate::ui::{field, lines, terminal};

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
        NextReason,
        PreviousReason,
        NewTask,
        Find,
        GoToFound,
        ShowUsage,
        ShowClosed,
        ShowIssues,
        ShowDevices,
        ShowLead,
        ReadIssue,
        OpenOnGitHub,
        ChangeView,
        ShowMenu,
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
        Clear
    ]
);

/// Does this about the chosen task, or asks first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Action)]
#[action(namespace = nook, no_json)]
pub struct Act(pub Do);

/// What stands under one heading in the help.
pub struct Keys {
    pub about: &'static str,
    pub rows: &'static [(&'static str, &'static str)],
}

pub const HELP: [Keys; 4] = [
    Keys {
        about: "Go around",
        rows: &[
            ("h j k l, arrows", "Move between cards"),
            ("g, G", "First and last card of a column"),
            ("enter", "Open the task"),
            ("tab, shift+tab", "Next and previous task that needs you"),
            ("ctrl+j, ctrl+k", "Next and previous project"),
            ("ctrl+f, /", "Find a card by its title"),
            ("esc, q", "Close what is in front"),
        ],
    },
    Keys {
        about: "Decide about a task",
        rows: &[
            ("a", "Approve"),
            ("r", "Reject"),
            ("f", "Fix"),
            ("t", "Resume"),
            ("T", "Retry"),
            ("c", "Check again"),
            ("s", "Stop"),
            ("D", "Drop"),
            ("i, i p", "Talk to the agent, or to the lead"),
            ("p", "Pull request"),
            ("m", "Merge"),
            ("C", "Change"),
        ],
    },
    Keys {
        about: "In a task",
        rows: &[
            ("n, N", "Next and previous reason"),
            ("w", "Review or all details"),
            ("W", "Lines or side by side"),
            ("o", "Read the issue"),
            ("O", "Open on GitHub"),
        ],
    },
    Keys {
        about: "Open",
        rows: &[
            ("n", "New task"),
            ("S", "Issues"),
            ("v", "Closed tasks"),
            ("u", "Usage"),
            ("space", "Menu"),
            ("?", "This help"),
        ],
    },
];

/// Letters are for the board and for a task, and never for what is being written.
pub fn bind(cx: &mut App) {
    const BOARD: Option<&str> = Some("Board && !Field");
    const TASK: Option<&str> = Some("Task && !Field");
    const BOTH: Option<&str> = Some("(Board || Task) && !Field");
    const LIST: Option<&str> = Some("List && !Field");
    cx.bind_keys([
        KeyBinding::new("h", Left, BOARD),
        KeyBinding::new("left", Left, BOARD),
        KeyBinding::new("j", Down, BOTH),
        KeyBinding::new("down", Down, BOTH),
        KeyBinding::new("k", Up, BOTH),
        KeyBinding::new("up", Up, BOTH),
        KeyBinding::new("l", Right, BOARD),
        KeyBinding::new("right", Right, BOARD),
        KeyBinding::new("g", First, BOTH),
        KeyBinding::new("home", First, BOTH),
        KeyBinding::new("shift-g", Last, BOTH),
        KeyBinding::new("end", Last, BOTH),
        KeyBinding::new("ctrl-d", PageDown, BOTH),
        KeyBinding::new("ctrl-u", PageUp, BOTH),
        KeyBinding::new("pagedown", PageDown, BOTH),
        KeyBinding::new("pageup", PageUp, BOTH),
        KeyBinding::new("enter", OpenTask, BOARD),
        KeyBinding::new("tab", NextWaiting, BOTH),
        KeyBinding::new("shift-tab", PreviousWaiting, BOTH),
        KeyBinding::new("ctrl-j", NextProject, BOARD),
        KeyBinding::new("ctrl-down", NextProject, BOARD),
        KeyBinding::new("ctrl-k", PreviousProject, BOARD),
        KeyBinding::new("ctrl-up", PreviousProject, BOARD),
        KeyBinding::new("n", NewTask, BOARD),
        KeyBinding::new("/", Find, BOARD),
        KeyBinding::new("u", ShowUsage, BOARD),
        KeyBinding::new("v", ShowClosed, BOARD),
        KeyBinding::new("shift-s", ShowIssues, BOARD),
        KeyBinding::new("space", ShowMenu, BOARD),
        KeyBinding::new("?", ShowHelp, BOTH),
        KeyBinding::new("shift-/", ShowHelp, BOTH),
        KeyBinding::new("o", ReadIssue, BOTH),
        KeyBinding::new("shift-o", OpenOnGitHub, BOTH),
        KeyBinding::new("n", NextReason, TASK),
        KeyBinding::new("shift-n", PreviousReason, TASK),
        KeyBinding::new("w", ChangeView, TASK),
        KeyBinding::new("shift-w", ChangeSides, TASK),
        KeyBinding::new("enter", Confirm, TASK),
        KeyBinding::new("a", Act(Do::Approve), BOTH),
        KeyBinding::new("r", Act(Do::Reject), BOTH),
        KeyBinding::new("f", Act(Do::Fix), BOTH),
        KeyBinding::new("t", Act(Do::Resume), BOTH),
        KeyBinding::new("shift-t", Act(Do::Retry), BOTH),
        KeyBinding::new("c", Act(Do::Recheck), BOTH),
        KeyBinding::new("s", Act(Do::Stop), BOTH),
        KeyBinding::new("shift-d", Act(Do::Drop), BOTH),
        KeyBinding::new("i", Act(Do::Talk), BOTH),
        KeyBinding::new("i t", Act(Do::Talk), BOARD),
        KeyBinding::new("i p", ShowLead, BOARD),
        KeyBinding::new("shift-e", Act(Do::EditPrompt), BOTH),
        KeyBinding::new("shift-u", Act(Do::Update), BOTH),
        KeyBinding::new("shift-x", Act(Do::ClosePullRequest), BOTH),
        KeyBinding::new("p", Act(Do::OpenPullRequest), BOTH),
        KeyBinding::new("m", Act(Do::Merge), BOTH),
        KeyBinding::new("shift-c", Act(Do::Change), BOTH),
    ]);
    cx.bind_keys([
        KeyBinding::new("j", Down, LIST),
        KeyBinding::new("down", Down, LIST),
        KeyBinding::new("k", Up, LIST),
        KeyBinding::new("up", Up, LIST),
        KeyBinding::new("g", First, LIST),
        KeyBinding::new("shift-g", Last, LIST),
        KeyBinding::new("enter", Confirm, LIST),
        KeyBinding::new("escape", Close, Some("Layer && !Terminal")),
        // Empties the search first.
        KeyBinding::new("escape", Close, Some("Board")),
        KeyBinding::new("q", Close, Some("Layer && !Terminal && !Field")),
        KeyBinding::new("cmd-enter", Confirm, Some("Layer && !Terminal")),
        KeyBinding::new("enter", Confirm, Some("Dialog && !Field")),
        KeyBinding::new("tab", NextPart, Some("Dialog")),
        KeyBinding::new("shift-tab", PreviousPart, Some("Dialog")),
        KeyBinding::new("right", NextPart, Some("Dialog && !Field")),
        KeyBinding::new("left", PreviousPart, Some("Dialog && !Field")),
        KeyBinding::new("enter", Confirm, Some("Talk && !Terminal")),
        KeyBinding::new("i", Confirm, Some("Talk && !Terminal")),
        KeyBinding::new("a", Decided, Some("Talk && !Terminal")),
        KeyBinding::new("f", Finish, Some("Talk && !Terminal")),
        KeyBinding::new("c", Clear, Some("Talk && !Terminal")),
        KeyBinding::new("pageup", PageUp, Some("Talk && !Terminal")),
        KeyBinding::new("pagedown", PageDown, Some("Talk && !Terminal")),
        KeyBinding::new("cmd-n", NewTask, None),
        KeyBinding::new("cmd-f", Find, Some("Board")),
        KeyBinding::new("ctrl-f", Find, BOARD),
        KeyBinding::new("cmd-w", CloseWindow, None),
        KeyBinding::new("cmd-m", Minimize, None),
        KeyBinding::new("cmd-h", Hide, None),
        KeyBinding::new("alt-cmd-h", HideOthers, None),
        KeyBinding::new("ctrl-cmd-f", ToggleFullScreen, None),
        KeyBinding::new("cmd-q", Quit, None),
    ]);
    cx.bind_keys(field::bindings());
    // After those of every field, so that it goes before them.
    cx.bind_keys([KeyBinding::new("down", GoToFound, Some("Find > Field"))]);
    cx.bind_keys(lines::bindings());
    cx.bind_keys(terminal::bindings());
}

pub fn set_menus(cx: &App) {
    cx.set_menus([
        Menu::new("nook").items([
            MenuItem::action("Devices", ShowDevices),
            MenuItem::action("Usage", ShowUsage),
            MenuItem::separator(),
            MenuItem::action("Hide nook", Hide),
            MenuItem::action("Hide Others", HideOthers),
            MenuItem::separator(),
            MenuItem::action("Quit nook", Quit),
        ]),
        Menu::new("Task").items([
            MenuItem::action("New Task", NewTask),
            MenuItem::action("Issues", ShowIssues),
            MenuItem::action("Closed Tasks", ShowClosed),
            MenuItem::separator(),
            MenuItem::action("Next That Needs You", NextWaiting),
            MenuItem::action("Previous That Needs You", PreviousWaiting),
            MenuItem::separator(),
            MenuItem::action("Close Window", CloseWindow),
        ]),
        Menu::new("Edit").items([
            MenuItem::os_action("Undo", field::Undo, OsAction::Undo),
            MenuItem::os_action("Redo", field::Redo, OsAction::Redo),
            MenuItem::separator(),
            MenuItem::os_action("Cut", field::Cut, OsAction::Cut),
            MenuItem::os_action("Copy", field::Copy, OsAction::Copy),
            MenuItem::os_action("Paste", field::Paste, OsAction::Paste),
            MenuItem::os_action("Select All", field::SelectAll, OsAction::SelectAll),
        ]),
        Menu::new("Window").items([
            MenuItem::action("Minimize", Minimize),
            MenuItem::action("Enter Full Screen", ToggleFullScreen),
        ]),
        Menu::new("Help").items([MenuItem::action("Words, Marks, and Keys", ShowHelp)]),
    ]);
}
