//! The keys, which are those of the terminal UI, and the menu of the system.

use gpui::{Action, App, KeyBinding, Menu, MenuItem, OsAction, actions};
use nook_app_model::action::Do;
use nook_words::say;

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
    /// The keys, and what they do.
    pub rows: Vec<(&'static str, &'static str)>,
}

#[must_use]
pub fn help() -> [Keys; 4] {
    [
        Keys {
            about: say!("Go around"),
            rows: vec![
                (say!("h j k l, arrows"), say!("Move between tasks")),
                ("g, G", say!("First and last task of a column")),
                ("enter", say!("Open the task")),
                (
                    "tab, shift+tab",
                    say!("Next and previous task that needs you"),
                ),
                ("ctrl+j, ctrl+k", say!("Next and previous project")),
                ("ctrl+f, /", say!("Find a task by its title")),
                ("esc, q", say!("Close what is in front")),
            ],
        },
        Keys {
            about: say!("Decide about a task"),
            rows: vec![
                ("a", say!("Approve")),
                ("r", say!("Reject")),
                ("f", say!("Fix")),
                ("t", say!("Resume")),
                ("T", say!("Retry")),
                ("c", say!("Check again")),
                ("s", say!("Stop")),
                ("D", say!("Drop")),
                ("i, i p", say!("Talk to the agent, or to the lead")),
                ("p", say!("Pull request")),
                ("m", say!("Merge")),
                ("C", say!("Change")),
            ],
        },
        Keys {
            about: say!("In a task"),
            rows: vec![
                ("n, N", say!("Next and previous reason")),
                ("w", say!("Review or all details")),
                ("W", say!("Lines or side by side")),
                ("o", say!("Read the issue")),
                ("O", say!("Open on GitHub")),
            ],
        },
        Keys {
            about: say!("Open"),
            rows: vec![
                ("n", say!("New task")),
                ("S", say!("Issues")),
                ("v", say!("Closed tasks")),
                ("u", say!("Usage")),
                ("space", say!("Menu")),
                ("?", say!("This help")),
            ],
        },
    ]
}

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

/// In the language of now.
pub fn set_menus(cx: &App) {
    cx.set_menus([
        Menu::new("nook").items([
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
