//! What each key that a person can change does in the app. Which there are, and in which window, is
//! said by [`KeyAction`], for the terminal UI too.

use gpui::{Action, KeyContext};
use nook_app_model::action::Do;
use nook_app_model::nook_client::ui_settings::{Key, KeyAction, Window};

use super::{
    Act, AddProject, ChangeSides, ChangeView, Clear, Close, CloseTerminal, Confirm, Decided, Down,
    Find, Finish, First, Fold, GoToBoard, Last, Leave, Left, LookForVersion, NewTask, NextFound,
    NextProject, NextReason, NextWaiting, OpenOnGitHub, OpenTask, OpenTerminalOfProject,
    OpenTerminalOfTask, PageDown, PageUp, PreviousFound, PreviousProject, PreviousReason,
    PreviousWaiting, ReadIssue, Right, ShowClosed, ShowHelp, ShowIssues, ShowLead, ShowMenu,
    ShowSettings, ShowUsage, StopProject, SwitchPlaces, SwitchSidebar, TalkToGroup, TalkToProject,
    Up, UpdateBase,
};

/// Where the keys of the window count. Letters are never for what is being written.
pub(super) fn context(window: Window) -> &'static str {
    match window {
        Window::Board => "Board && !Field && !Places",
        Window::Details => "Task && !Field",
        Window::Closed => "Closed",
        Window::Talk => "Talk && !Terminal",
        Window::Lead => "Lead && !Terminal",
        Window::Terminal => "Shell && !Terminal",
        Window::Projects => "Places",
    }
}

/// Where somebody is who presses a key there.
#[must_use]
pub fn window_of(stack: &[KeyContext]) -> Option<Window> {
    let names = [
        ("Places", Window::Projects),
        ("Board", Window::Board),
        ("Task", Window::Details),
        ("Closed", Window::Closed),
        ("Talk", Window::Talk),
        ("Lead", Window::Lead),
        ("Shell", Window::Terminal),
    ];
    let is_there = |name| stack.iter().any(|context| context.contains(name));
    let found = names.into_iter().find(|(name, _)| is_there(name));
    found.map(|(_, window)| window)
}

/// What the app does for `action` in `window`, if it does that there.
#[must_use]
pub fn does(action: KeyAction, window: Window) -> Option<Box<dyn Action>> {
    use KeyAction as Key;
    use Window::{Board, Closed, Details, Lead, Projects, Talk, Terminal as Shell};

    let does: Box<dyn Action> = match (action, window) {
        (Key::Menu, Board | Projects) => Box::new(ShowMenu),
        (Key::Help, _) => Box::new(ShowHelp),
        (Key::Leave, Board | Projects) => Box::new(Leave),
        (Key::Open, Board) => Box::new(OpenTask),
        (Key::Open | Key::Right, Projects) => Box::new(GoToBoard),
        (Key::Open, _) | (Key::Talk, Talk | Lead) | (Key::Terminal, Shell) => Box::new(Confirm),
        (Key::Back, Details | Closed | Talk | Lead | Shell)
        | (Key::Left, Projects)
        | (Key::Closed, Closed) => Box::new(Close),
        (Key::Down, Projects) | (Key::NextProject, Board | Projects) => Box::new(NextProject),
        (Key::Up, Projects) | (Key::PreviousProject, Board | Projects) => Box::new(PreviousProject),
        (Key::Down, _) => Box::new(Down),
        (Key::Up, _) => Box::new(Up),
        (Key::Left, Board) => Box::new(Left),
        (Key::Right, Board) => Box::new(Right),
        (Key::First, _) => Box::new(First),
        (Key::Last, _) => Box::new(Last),
        (Key::HalfDown, Board | Details | Closed | Talk | Lead | Shell) => Box::new(PageDown),
        (Key::HalfUp, Board | Details | Closed | Talk | Lead | Shell) => Box::new(PageUp),
        (Key::NextNeeding, Board | Details) => Box::new(NextWaiting),
        (Key::PreviousNeeding, Board | Details) => Box::new(PreviousWaiting),
        (Key::Projects, Board | Projects) => Box::new(SwitchPlaces),
        (Key::SwitchList, Board | Projects) => Box::new(SwitchSidebar),
        (Key::Closed, Board) => Box::new(ShowClosed),
        (Key::Usage, Board | Projects) => Box::new(ShowUsage),
        (Key::UpdateNook, Board | Projects) => Box::new(LookForVersion),
        (Key::UpdateBase, Board | Projects) => Box::new(UpdateBase),
        (Key::Settings, Board | Projects) => Box::new(ShowSettings),
        // The window reads them anew, and says which of them wait.
        (Key::WaitingIssues | Key::ReadIssues, Board) => Box::new(ShowIssues),
        (Key::Find, Board) => Box::new(Find),
        (Key::NextMatch, Board) => Box::new(NextFound),
        (Key::PreviousMatch, Board) => Box::new(PreviousFound),
        // There, the reasons are what a person goes through.
        (Key::NextMatch, Details) => Box::new(NextReason),
        (Key::PreviousMatch, Details) => Box::new(PreviousReason),
        (Key::New, Board | Details | Closed | Talk) => Box::new(NewTask),
        // On the board, they only begin those that follow them.
        (Key::Talk | Key::Terminal, Board) => return None,
        (Key::Talk, Details | Closed) | (Key::TalkToTask, Board) => Box::new(Act(Do::Talk)),
        (Key::Talk, Projects) => Box::new(ShowLead),
        (Key::TalkToProject, Board) => Box::new(TalkToProject),
        (Key::TalkToGroup, Board) => Box::new(TalkToGroup),
        (Key::TerminalOfTask, Board) | (Key::Terminal, Details | Talk) => {
            Box::new(OpenTerminalOfTask)
        }
        (Key::TerminalOfProject, Board) | (Key::Terminal, Projects) => {
            Box::new(OpenTerminalOfProject)
        }
        (Key::CloseTerminal, Shell) => Box::new(CloseTerminal),
        (Key::Asked, Board | Details | Closed | Talk) => Box::new(ReadIssue),
        (Key::Page, Board | Details | Closed | Talk) => Box::new(OpenOnGitHub),
        (Key::Decided, Talk) => Box::new(Decided),
        (Key::Finish, Talk) => Box::new(Finish),
        (Key::Clear, Lead) => Box::new(Clear),
        (Key::AddProject, Projects) => Box::new(AddProject),
        (Key::StopProject, Projects) => Box::new(StopProject),
        (Key::Fold, Projects) => Box::new(Fold),
        (_, Board | Details | Closed | Talk) => Box::new(Act(decides(action)?)),
        (_, Lead | Shell | Projects) => return None,
    };
    Some(does)
}

/// What a key does that no action has, which [`ui_settings::Keys::besides`] names.
///
/// [`ui_settings::Keys::besides`]: nook_app_model::nook_client::ui_settings::Keys::besides
pub(super) fn does_besides(key: Key) -> Option<Box<dyn Action>> {
    Some(match key.to_string().as_str() {
        "pagedown" => Box::new(PageDown),
        "pageup" => Box::new(PageUp),
        "w" => Box::new(ChangeView),
        "W" => Box::new(ChangeSides),
        _ => return None,
    })
}

/// What a person decides about a task.
fn decides(action: KeyAction) -> Option<Do> {
    Some(match action {
        KeyAction::Approve => Do::Approve,
        KeyAction::Reject => Do::Reject,
        KeyAction::Stop => Do::Stop,
        KeyAction::Change => Do::Change,
        KeyAction::Fix => Do::Fix,
        KeyAction::Resume => Do::Resume,
        KeyAction::Retry => Do::Retry,
        KeyAction::Prompt => Do::EditPrompt,
        KeyAction::Update => Do::Update,
        KeyAction::Recheck => Do::Recheck,
        KeyAction::PullRequest => Do::OpenPullRequest,
        KeyAction::Merge => Do::Merge,
        KeyAction::HoldMerge => Do::HoldMerge,
        KeyAction::ClosePullRequest => Do::ClosePullRequest,
        KeyAction::Drop => Do::Drop,
        _ => return None,
    })
}
