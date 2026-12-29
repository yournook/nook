//! The conversation with an interactive agent: its screen, and who the keys are for.
//!
//! The state is that of this UI. The daemon knows the agent and its terminal, and it
//! decides when the session is over. That a conversation is decided is a note of the
//! user, which no rule looks at.
//!
//! The conversation is with an agent that runs, or it is a new one about a task that
//! has stopped, which the daemon is asked to start.

use std::collections::BTreeSet;
use std::num::NonZeroU16;
use std::time::{Duration, SystemTime};

use nook_client::text::one_line;
use nook_core::project::ProjectName;
use nook_core::protocol::{Request, Response, SessionOutput};
use nook_core::task::{Task, TaskId, TaskState};
use nook_core::terminal::TerminalSize;
use nook_core::transition::Trigger;
use nook_core::turn::Turn;
use nook_core::ui_settings::{KeyAction, Keys};
use ratatui::crossterm::event::{
    Event, KeyCode, KeyEventKind, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use ratatui::layout::Rect;
use vt100::{MouseProtocolMode, Parser, Screen};

use crate::action::{Action, allows};
use crate::app::{App, Bottom, Layout, Link, waits_for_you};
use crate::asker::{Ask, Then};
use crate::clipboard::FromAgent;
use crate::encode;
use crate::input::LETTER_HINT;
use crate::keys::fill;
use crate::parts::{Button, control};
use crate::project_group::Card;
use crate::select::Place;
use crate::session::{Command, Update, What};
use crate::talk_changes::{Answered, TalkChanges};

/// How many rows can be scrolled back to.
const SCROLLBACK: usize = 5000;

/// How far the wheel moves the screen.
const WHEEL_ROWS: usize = 3;

/// What the agent writes to the clipboard this soon after the button of the mouse was
/// released in its screen is what the user has selected there.
pub(crate) const COPIES_WITHIN: Duration = Duration::from_secs(1);

/// What `f` does: what ends, and what follows. The same happens when the agent exits.
pub(crate) const END: &str = "end talk, run gates";

/// The conversations that the user marked as decided, each with the task and the
/// time at which its agent started.
pub(crate) type Decided = BTreeSet<(TaskId, SystemTime)>;

/// How long to wait before a lost way to the agent is tried again.
pub(crate) const AGAIN_AFTER: Duration = Duration::from_secs(2);

/// How far the session is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Phase {
    /// The agent has not started.
    Waiting,
    /// The keys go to the agent.
    Typing,
    /// The agent runs, and the keys are those of the UI.
    Beside,
    /// The user asked for the end of the session.
    Finishing,
    Ended,
}

/// An open conversation.
pub(crate) struct Talk {
    /// What tells its messages from those of an earlier one.
    pub(crate) number: u64,
    pub(crate) task: TaskId,
    pub(crate) phase: Phase,
    /// Set while the way to the agent is lost, although the session goes on. The phase stays,
    /// so that what the user types is not taken for keys of the UI.
    pub(crate) lost: Option<Lost>,
    pub(crate) parser: Parser<FromAgent>,
    /// The size that the agent was given last, once there was one to give.
    size: Option<TerminalSize>,
    turn: Turn,
    /// When the agent was told that the button of the mouse was released, as long as it
    /// may write the clipboard for that.
    released_at: Option<SystemTime>,
    /// What the agent has changed so far.
    pub(crate) changes: TalkChanges,
    /// The part that the user chose with `d`. `None` is the usual one, see
    /// [`part`](Self::part).
    chosen: Option<Part>,
}

/// A way to the agent that is lost.
#[derive(Debug)]
#[cfg_attr(test, derive(Clone))]
pub(crate) struct Lost {
    /// When it was lost, or `None` while it is tried again.
    since: Option<SystemTime>,
}

/// The parts of the conversation. With few columns, only one of them is shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Part {
    /// The terminal of the agent.
    Terminal,
    Changes,
}

#[cfg(test)]
impl Clone for Talk {
    fn clone(&self) -> Self {
        Self {
            lost: self.lost.clone(),
            parser: crate::fixtures::copy_of(&self.parser),
            turn: self.turn.clone(),
            changes: self.changes.clone(),
            ..*self
        }
    }
}

impl std::fmt::Debug for Talk {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Talk")
            .field("number", &self.number)
            .field("task", &self.task)
            .field("phase", &self.phase)
            .finish_non_exhaustive()
    }
}

/// Whether the user can talk to the agent of the task now.
pub(crate) fn is_open(overview: &Task) -> bool {
    let state = overview.state;
    let is_before = state.is_pending() || state == TaskState::Preparing;
    overview.interactive && (is_before || state == TaskState::Running)
}

/// Whether the agent of the task runs and talks to the user.
pub(crate) fn is_talking(overview: &Task) -> bool {
    overview.interactive && overview.state == TaskState::Running
}

/// Whether the user can start a conversation about the task. One whose worktree was
/// never ready has nothing to talk about.
pub(crate) fn can_start(overview: &Task) -> bool {
    let state = overview.state;
    let is_bare =
        state == TaskState::Error && overview.previous_state == Some(TaskState::Preparing);
    allows(state, &[Trigger::Talk]) && !is_bare
}

/// Whether the task has an open conversation, or the user can start one.
pub(crate) fn is_possible(overview: &Task) -> bool {
    is_open(overview) || can_start(overview)
}

/// A small button that opens the conversation of the task or starts one.
pub(crate) fn button(overview: &Task, keys: &Keys) -> Option<Button> {
    let name = if is_open(overview) {
        "go on talking"
    } else {
        "talk"
    };
    is_possible(overview).then(|| Button::of(keys, KeyAction::Talk, name))
}

/// The small button on the board, where the key asks who to talk to. So it is there for each task, and
/// without one.
pub(crate) fn on_the_board(keys: &Keys) -> Button {
    Button::of(keys, KeyAction::Talk, "talk…")
}

/// The `button` of a task as the board has it.
pub(crate) fn as_on_the_board(button: Button, keys: &Keys) -> Button {
    let asks = on_the_board(keys);
    if button.press() == asks.press() {
        asks
    } else {
        button
    }
}

/// The place of the conversation among `actions`: after the decisions, a fix, and the
/// pull request.
pub(crate) fn place_among(actions: &[Action]) -> usize {
    let decides = |action: &&Action| {
        matches!(
            action,
            Action::Approve
                | Action::Reject
                | Action::Fix
                | Action::RerunCi
                | Action::PullRequest
                | Action::Merge
        )
    };
    actions.iter().take_while(decides).count()
}

/// Small buttons for `actions` of the task `overview`, with `talk` among them.
pub(crate) fn buttons_with(
    talk: Option<Button>,
    overview: &Task,
    actions: &[Action],
    keys: &Keys,
) -> Vec<Button> {
    let small = actions.iter().map(|it| it.button(overview, keys));
    let mut all: Vec<Button> = small.collect();
    if let Some(talk) = talk {
        all.insert(place_among(actions), talk);
    }
    all
}

impl Part {
    pub(crate) fn other(self) -> Self {
        match self {
            Self::Terminal => Self::Changes,
            Self::Changes => Self::Terminal,
        }
    }

    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Terminal => "terminal",
            Self::Changes => "changes",
        }
    }
}

impl Talk {
    fn new(number: u64, task: TaskId, now: SystemTime) -> Self {
        Self {
            number,
            task,
            phase: Phase::Waiting,
            lost: None,
            parser: empty_terminal(),
            size: None,
            turn: Turn::new(now),
            released_at: None,
            changes: TalkChanges::default(),
            chosen: None,
        }
    }

    /// Whether the user can go on talking.
    pub(crate) fn is_open(&self) -> bool {
        matches!(self.phase, Phase::Typing | Phase::Beside)
    }

    /// Whether the agent gets what the mouse does in its screen.
    pub(crate) fn agent_has_the_mouse(&self) -> bool {
        let mode = self.parser.screen().mouse_protocol_mode();
        self.is_open() && mode != MouseProtocolMode::None
    }

    /// Whether the agent seems to work. It says nothing about that itself, so this
    /// only looks at when it printed something.
    pub(crate) fn works(&self, now: SystemTime) -> bool {
        self.is_open() && self.turn.works(now)
    }

    /// The part that is shown if there is room for one, and that the keys of the UI
    /// scroll. The changes are beside the terminal on a wide screen, where the wheel
    /// is enough for the terminal.
    pub(crate) fn part(&self, layout: Layout) -> Part {
        self.chosen.unwrap_or(match layout {
            Layout::Columns => Part::Changes,
            Layout::List => Part::Terminal,
        })
    }

    /// Why the changes are not known. After the end, the daemon has no answer, and what
    /// it said last is right.
    pub(crate) fn changes_failure(&self) -> Option<&str> {
        let failure = self.changes.failure();
        failure.filter(|_| self.phase != Phase::Ended)
    }

    /// The number of changed files, if it is known.
    pub(crate) fn changed(&self) -> Option<u64> {
        let total = self.changes.total();
        total.filter(|_| self.changes_failure().is_none())
    }

    /// Gives the agent the keys, and shows its terminal.
    fn type_to_agent(&mut self) {
        (self.phase, self.chosen) = (Phase::Typing, None);
    }

    /// Shows `rows` more rows of what scrolled away from the terminal, or fewer.
    pub(crate) fn scroll_terminal(&mut self, rows: isize) {
        scroll_back(self.parser.screen_mut(), rows);
    }

    /// Moves what is shown of `part` down by `rows`, or up.
    fn scroll(&mut self, part: Part, rows: isize) {
        match (part, self.changes.pager()) {
            (Part::Terminal, _) => self.scroll_terminal(-rows),
            (Part::Changes, Some(pager)) => pager.scroll(rows),
            (Part::Changes, None) => {}
        }
    }

    /// Goes to the first or the last row of `part`.
    fn go_to_end(&mut self, part: Part, last: bool) {
        match (part, self.changes.pager()) {
            (Part::Terminal, _) => {
                let rows = if last { 0 } else { SCROLLBACK };
                self.parser.screen_mut().set_scrollback(rows);
            }
            (Part::Changes, Some(pager)) if last => pager.go_to_end(),
            (Part::Changes, Some(pager)) => pager.go_to_start(),
            (Part::Changes, None) => {}
        }
    }
}

pub(crate) fn empty_terminal() -> Parser<FromAgent> {
    let TerminalSize { rows, cols } = TerminalSize::DEFAULT;
    Parser::new_with_callbacks(rows, cols, SCROLLBACK, FromAgent::default())
}

/// What an event is for an agent that has the keys.
pub(crate) enum Typed {
    /// `ctrl+g`, the only key that is not for the agent.
    Stop,
    /// A letter of another script with ctrl. With exact keys, that is `ctrl+g` on a Russian
    /// keyboard.
    OtherScript,
    Bytes {
        bytes: Vec<u8>,
        /// Whether they end a message.
        is_message: bool,
        is_ctrl_c: bool,
    },
    /// Where the mouse is decides.
    Mouse,
    Nothing,
}

impl Typed {
    /// What is said about it, if `who` has the keys.
    pub(crate) fn says(&self, who: &str) -> Bottom {
        match self {
            Self::OtherScript => Bottom::Wrong(LETTER_HINT.to_owned()),
            Self::Bytes {
                is_ctrl_c: true, ..
            } => Bottom::Message(format!("ctrl+c went to the {who}. ctrl+g stops typing.")),
            _ => Bottom::Keys,
        }
    }
}

/// What `event` is for an agent with this `screen`.
pub(crate) fn typed(event: &Event, screen: &Screen) -> Typed {
    match event {
        Event::Key(key) if key.kind != KeyEventKind::Release => {
            if *key == control('g') {
                return Typed::Stop;
            }
            let is_control = key.modifiers.contains(KeyModifiers::CONTROL);
            if is_control && matches!(key.code, KeyCode::Char(char) if !char.is_ascii()) {
                return Typed::OtherScript;
            }
            Typed::Bytes {
                bytes: encode::key(*key, screen),
                is_message: key.code == KeyCode::Enter && key.modifiers.is_empty(),
                is_ctrl_c: key.code == KeyCode::Char('c') && key.modifiers == KeyModifiers::CONTROL,
            }
        }
        Event::Paste(text) => {
            let bytes = encode::paste(text, screen);
            Typed::Bytes {
                // Each line is sent at once if the agent does not know what a paste is.
                is_message: !screen.bracketed_paste() && bytes.contains(&b'\r'),
                bytes,
                is_ctrl_c: false,
            }
        }
        Event::Mouse(_) => Typed::Mouse,
        Event::Key(_) | Event::FocusGained | Event::FocusLost | Event::Resize(..) => Typed::Nothing,
    }
}

/// Shows `rows` more rows of what scrolled away from a terminal, or fewer.
pub(crate) fn scroll_back(screen: &mut Screen, rows: isize) {
    let at = screen.scrollback().saturating_add_signed(rows);
    screen.set_scrollback(at);
}

/// Moves the screen of an agent. One that has the whole screen gets arrows, as from other
/// terminals.
pub(crate) fn wheel(screen: &mut Screen, up: bool) -> Option<Vec<u8>> {
    if screen.alternate_screen() {
        let code = if up { KeyCode::Up } else { KeyCode::Down };
        return Some(encode::key(code.into(), screen).repeat(WHEEL_ROWS));
    }
    let rows = isize::try_from(WHEEL_ROWS).unwrap_or(1);
    scroll_back(screen, if up { rows } else { -rows });
    None
}

/// What `mouse` does over the terminal of an agent, drawn in `area`: the bytes for the agent, or
/// `None` once the screen was moved.
pub(crate) fn moused(
    screen: &mut Screen,
    mouse: MouseEvent,
    area: Rect,
    is_typing: bool,
) -> Option<Vec<u8>> {
    let at = (mouse.column - area.x, mouse.row - area.y);
    let bytes = { is_typing.then(|| encode::mouse(mouse.kind, mouse.modifiers, at, screen)) };
    let bytes = bytes.flatten().or_else(|| match mouse.kind {
        MouseEventKind::ScrollUp => wheel(screen, true),
        MouseEventKind::ScrollDown => wheel(screen, false),
        _ => None,
    });
    bytes.filter(|_| is_typing)
}

pub(crate) fn is_within(since: Option<SystemTime>, time: Duration, now: SystemTime) -> bool {
    // A clock that was set back does not make it longer.
    since.is_some_and(|since| now.duration_since(since).is_ok_and(|ago| ago < time))
}

impl App {
    /// Whether the keys go to the agent now.
    pub(crate) fn types_to_the_agent(&self) -> bool {
        self.talk
            .as_ref()
            .is_some_and(|talk| talk.phase == Phase::Typing)
            && !self.is_covered()
            && !self.bottom.asks()
    }

    /// Opens the conversation of the current task, or asks the daemon to start one, or
    /// says why there is none.
    pub(crate) fn talk_to_current(&mut self) {
        let space = self.spaces.shown();
        let Some(overview) = self.current().and_then(|id| space.live.task(id)) else {
            self.bottom = Bottom::Wrong("There is no task here.".to_owned());
            return;
        };
        let (id, state) = (overview.id, overview.state);
        if is_open(overview) {
            self.open_talk(id);
        } else if can_start(overview) {
            self.start_talk(id);
        } else {
            let keys = &self.keys();
            self.bottom = Bottom::Wrong(match state {
                TaskState::Error => {
                    let retries = fill(keys, "<retry> runs it again.");
                    format!("The worktree of task {id} was never ready. {retries}")
                }
                TaskState::Cleaned => format!("Task {id} is {state}, so its worktree is gone."),
                TaskState::Merged => format!("Task {id} was merged, so its worktree is gone."),
                TaskState::Dropped => {
                    let helps = fill(keys, "<resume> resumes it, <retry> retries it.");
                    format!("Task {id} is {state}, so its worktree is gone. {helps}")
                }
                _ if overview.interactive => {
                    format!("Task {id} is {state}, so its conversation has ended.")
                }
                _ => format!("The agent of task {id} works alone."),
            });
        }
    }

    /// Asks the daemon to start a conversation about task `id`, unless it was asked
    /// and has not answered.
    fn start_talk(&mut self, id: TaskId) {
        if let Err(why) = self.ensure_same_version() {
            self.bottom = Bottom::Wrong(why);
            return;
        }
        let space = self.spaces.shown_mut();
        if !space.starting.insert(id) {
            return;
        }
        let project = space.project.clone();
        self.bottom = Bottom::Message(format!("Starting a conversation about task {id}."));
        let then = Then::Started {
            project: project.clone(),
            task: id,
        };
        let request = Request::StartConversation { project, task: id };
        self.asks.push(Ask::daemon(request, then));
    }

    /// Takes in whether the daemon started a conversation about task `id` of
    /// `project`, and what to say after that. It opens unless the user went on to something
    /// else, or to another project.
    pub(crate) fn talk_started(
        &mut self,
        project: &ProjectName,
        id: TaskId,
        result: Result<String, String>,
    ) {
        if let Some(space) = self.spaces.by_project_mut(project) {
            space.starting.remove(&id);
        }
        let is_elsewhere = self.spaces.shown().project != *project
            || self.list_has_keys()
            || self.is_covered()
            || self.lead.is_some()
            || self.bottom.asks()
            || self.current() != Some(id);
        match result {
            Err(error) => self.tell_about(
                project,
                Bottom::Wrong(format!(
                    "No conversation about task {id}: {}",
                    one_line(&error)
                )),
            ),
            Ok(but) => {
                // Short, so that what is wrong is not cut off.
                let warns = (!but.is_empty())
                    .then(|| Bottom::Message(format!("Task {id} talks with you.{but}")));
                if is_elsewhere {
                    let keys = self.settings.keys();
                    let says = warns.unwrap_or_else(|| Bottom::Message(waits_for_you(id, keys)));
                    self.tell_about(project, says);
                } else {
                    self.bottom = warns.unwrap_or(Bottom::Keys);
                    self.open_talk(id);
                }
            }
        }
    }

    /// Opens the conversation of task `id` over its details.
    pub(crate) fn open_talk(&mut self, id: TaskId) {
        let space = self.spaces.shown().number;
        self.spaces.select(Card { space, task: id });
        self.open_details_of(id);
        self.notifier.forget(space, id);
        if matches!(self.bottom, Bottom::TalkTo(_)) {
            self.bottom = Bottom::Keys;
        }
        self.talk = Some(Talk::new(self.next_number(), id, self.clock));
    }

    /// Closes the conversation. An agent that runs goes on.
    pub(crate) fn close_talk(&mut self) -> Option<Talk> {
        let talk = self.talk.take()?;
        self.to_session.push(Command::Close);
        Some(talk)
    }

    /// Goes back to the details.
    pub(crate) fn leave_talk(&mut self) {
        let Some(talk) = self.close_talk() else {
            return;
        };
        if talk.is_open() || talk.phase == Phase::Waiting {
            let goes_on = fill(&self.keys(), "<talk> goes on talking.");
            let there = format!("The agent of task {} is still there. {goes_on}", talk.task);
            self.bottom = Bottom::Message(there);
        }
    }

    /// Whether the user marked the open conversation as decided.
    pub(crate) fn is_decided(&self, overview: &Task) -> bool {
        let session = (overview.id, overview.state_since);
        is_talking(overview) && self.spaces.shown().decided.contains(&session)
    }

    fn set_decided(&mut self, task: TaskId, decided: bool) {
        let space = self.spaces.shown_mut();
        let Some(overview) = space.live.task(task).filter(|it| is_talking(it)) else {
            return;
        };
        let session = (task, overview.state_since);
        if decided {
            space.decided.insert(session);
        } else {
            space.decided.remove(&session);
        }
    }

    /// Passes `bytes` to the agent. `is_message` is whether they end a message.
    fn type_bytes(&mut self, bytes: Vec<u8>, is_message: bool) {
        let now = self.clock;
        let Some(talk) = self.talk.as_mut().filter(|_| !bytes.is_empty()) else {
            return;
        };
        if talk.lost.is_some() {
            let why = "There is no way to the agent now, so it did not get this.";
            self.bottom = Bottom::Wrong(why.to_owned());
            return;
        }
        talk.parser.screen_mut().set_scrollback(0);
        if is_message {
            talk.turn.told(now);
            let id = talk.task;
            self.set_decided(id, false);
        } else {
            talk.turn.stirred(now);
        }
        self.to_session.push(Command::Type(bytes));
    }

    /// Passes `event` to the agent if the user types to it. Returns whether that was
    /// all.
    pub(crate) fn talk_event(&mut self, event: &Event) -> bool {
        if self.is_typed_to_nobody(event) {
            return true;
        }
        if self.lead.is_some() {
            return self.lead_event(event);
        }
        if !self.types_to_the_agent() {
            return false;
        }
        let Some(talk) = &mut self.talk else {
            return false;
        };
        let typed = match typed(event, talk.parser.screen()) {
            Typed::Mouse => return false,
            Typed::Nothing => return true,
            typed => typed,
        };
        talk.released_at = None;
        self.bottom = typed.says("agent");
        match typed {
            Typed::Stop => talk.phase = Phase::Beside,
            Typed::Bytes {
                bytes, is_message, ..
            } => self.type_bytes(bytes, is_message),
            Typed::OtherScript | Typed::Mouse | Typed::Nothing => {}
        }
        true
    }

    /// Does what `ctrl` with `code` does in the conversation, if that cannot be changed.
    pub(crate) fn talk_control(&mut self, code: KeyCode) {
        let Some(talk) = &mut self.talk else {
            return;
        };
        match code {
            // The button for it was clicked.
            KeyCode::Char('g') if talk.phase == Phase::Typing => talk.phase = Phase::Beside,
            KeyCode::Char('g') if talk.is_open() => {
                talk.type_to_agent();
                let bytes = encode::key(control('g'), talk.parser.screen());
                self.bottom = Bottom::done("ctrl+g went to the agent.");
                self.type_bytes(bytes, false);
            }
            _ => {}
        }
    }

    /// Whether the open conversation takes `action`, which is to talk or to fix the task. It opens
    /// by itself, and ends by itself too, so until it is over it takes these also to do nothing.
    pub(crate) fn talk_takes(&mut self, action: KeyAction) -> bool {
        let Some(talk) = &mut self.talk else {
            return false;
        };
        if talk.is_open() && action == KeyAction::Talk {
            talk.type_to_agent();
            return true;
        }
        matches!(talk.phase, Phase::Waiting | Phase::Finishing)
    }

    /// Does what the key `code` does in the conversation, if that cannot be changed.
    pub(crate) fn talk_key(&mut self, code: KeyCode) {
        match code {
            KeyCode::Esc => self.leave_talk(),
            code => self.other_key(code),
        }
    }

    /// Does `action` in the conversation. Returns whether it is one of its own.
    pub(crate) fn talk_does(&mut self, action: KeyAction) -> bool {
        let Some(talk) = &mut self.talk else {
            return false;
        };
        let runs = talk.is_open();
        let part = talk.part(self.layout);
        // Both parts have the same height.
        let half = talk.size.map_or(0, |size| size.rows.get() / 2);
        let half = isize::try_from(half).unwrap_or(1);
        match action {
            KeyAction::Back => self.leave_talk(),
            KeyAction::Up => talk.scroll(part, -1),
            KeyAction::Down => talk.scroll(part, 1),
            KeyAction::HalfUp => talk.scroll(part, -half),
            KeyAction::HalfDown => talk.scroll(part, half),
            // The second `g` of `g g` changes nothing.
            KeyAction::First => talk.go_to_end(part, false),
            KeyAction::Last => talk.go_to_end(part, true),
            KeyAction::OtherPart => talk.chosen = Some(part.other()),
            // It can have ended since the button was drawn.
            KeyAction::Open | KeyAction::Decided | KeyAction::Finish if !runs => {}
            KeyAction::Open => talk.type_to_agent(),
            KeyAction::Decided => {
                let id = talk.task;
                let overview = self.spaces.shown().live.task(id);
                let decided = overview.is_some_and(|it| self.is_decided(it));
                self.set_decided(id, !decided);
            }
            KeyAction::Finish => self.finish_talk(),
            _ => return false,
        }
        true
    }

    /// Asks the daemon to end the session and to run the gates.
    fn finish_talk(&mut self) {
        let Some(talk) = self.talk.as_mut().filter(|talk| talk.is_open()) else {
            return;
        };
        talk.phase = Phase::Finishing;
        self.asks.push(Ask::daemon(
            Request::FinishSession {
                project: self.spaces.shown().project.clone(),
                task: talk.task,
            },
            Then::Finished { talk: talk.number },
        ));
    }

    /// Takes in that the daemon was asked to end the session `number`.
    pub(crate) fn finish_answered(&mut self, number: u64, result: Result<(), String>) {
        let open = self.talk.as_mut().filter(|talk| talk.number == number);
        if let Err(error) = result {
            if let Some(talk) = open.filter(|talk| talk.phase == Phase::Finishing) {
                talk.phase = Phase::Beside;
            }
            self.tell(Bottom::Wrong(format!("The session goes on: {error}")));
        }
    }

    /// Takes in what the agent of the session `number` has changed so far.
    pub(crate) fn changes_answered(&mut self, number: u64, answer: Answered) {
        let now = self.clock;
        if let Some(talk) = self.talk.as_mut().filter(|talk| talk.number == number) {
            talk.changes.answered(answer, now);
        }
    }

    /// Takes in what comes from a session.
    pub(crate) fn session(&mut self, update: Update) {
        if self.lead.is_some() {
            return self.lead_session(update);
        }
        let now = self.clock;
        let Some(talk) = &mut self.talk else {
            return;
        };
        if talk.number != update.number {
            return;
        }
        match update.what {
            What::Message(Response::SessionResized(size)) => {
                let is_back = talk.lost.take().is_some();
                if is_back {
                    // All that the agent printed comes again.
                    talk.parser = empty_terminal();
                }
                if talk.phase == Phase::Waiting {
                    talk.type_to_agent();
                    talk.turn.stirred(now);
                }
                talk.parser.screen_mut().set_size(size.rows, size.cols);
                if is_back {
                    self.tell(Bottom::Message("The agent is back.".to_owned()));
                }
            }
            What::Message(Response::SessionOutput(SessionOutput { bytes })) => {
                talk.parser.process(&bytes);
                talk.turn.printed(now);
                let copied = talk.parser.callbacks_mut().take();
                let may_copy = is_within(talk.released_at, COPIES_WITHIN, now);
                if let Some(text) = copied.filter(|_| may_copy)
                    && self.copy(&text)
                    && let Some(talk) = &mut self.talk
                {
                    talk.released_at = None;
                }
            }
            What::Message(_) => (talk.phase, talk.lost) = (Phase::Ended, None),
            What::Lost(why) => {
                let lost = Lost { since: Some(now) };
                if talk.lost.replace(lost).is_none() {
                    self.tell(Bottom::Wrong(format!("No way to the agent: {why}")));
                }
            }
        }
    }

    /// Gives the agent the size of the area where its screen is drawn, and asks for its
    /// changes from time to time, until the gates have run. Tries a lost way to the agent again
    /// once the board has its daemon back.
    pub(crate) fn settle_talk(&mut self) {
        if self.lead.is_some() {
            return self.settle_lead();
        }
        let now = self.clock;
        let Some(screen) = self.hits.text(Place::Agent) else {
            return;
        };
        let Some(talk) = &mut self.talk else {
            return;
        };
        let Some(size) = size_of(screen).or(talk.size) else {
            return;
        };
        let space = self.spaces.shown();
        let overview = space.live.task(talk.task);
        let opens = match (&mut talk.lost, &space.link) {
            (None, _) => talk.size.is_none(),
            (Some(_), Link::Live) if !overview.is_some_and(is_open) => {
                (talk.phase, talk.lost) = (Phase::Ended, None);
                false
            }
            (Some(lost), Link::Live) if !is_within(lost.since, AGAIN_AFTER, now) => {
                lost.since.take().is_some()
            }
            (Some(_), _) => false,
        };
        if opens {
            self.to_session.push(Command::Open {
                number: talk.number,
                project: space.project.clone(),
                task: talk.task,
                size,
            });
            talk.size = Some(size);
        } else if talk.is_open() && talk.lost.is_none() && talk.size != Some(size) {
            // Before there is a way to the agent, it would not get the size. So this waits.
            talk.turn.stirred(now);
            self.to_session.push(Command::Resize(size));
            talk.size = Some(size);
        }
        let is_active = overview.is_some_and(|overview| {
            let state = overview.state;
            matches!(state, TaskState::Running | TaskState::Verifying)
        });
        if talk.phase != Phase::Waiting && is_active && talk.changes.begin_to_ask(now) {
            self.asks.push(Ask::daemon(
                Request::ShowChanges {
                    project: space.project.clone(),
                    task: talk.task,
                    known: talk.changes.known(),
                },
                Then::Changes { talk: talk.number },
            ));
        }
    }

    /// The wheel over the changes moves them, also while the user types.
    pub(crate) fn scroll_changes(&mut self, rows: isize) {
        if let Some(lead) = &mut self.lead {
            lead.notes.scroll(rows);
        } else if let Some(talk) = &mut self.talk {
            talk.scroll(Part::Changes, rows);
        }
    }

    /// Gives the changes the keys, also while the user types.
    pub(crate) fn choose_changes(&mut self) {
        // The notes of a lead have them as soon as they are shown.
        if let Some(talk) = &mut self.talk {
            talk.chosen = Some(Part::Changes);
            if talk.phase == Phase::Typing {
                talk.phase = Phase::Beside;
            }
        }
    }

    /// Does what `mouse` does over the terminal of the agent, which is drawn in `area`.
    pub(crate) fn terminal_mouse(&mut self, mouse: MouseEvent, area: Rect) {
        if self.lead.is_some() {
            return self.lead_mouse(mouse, area);
        }
        let typing = self.types_to_the_agent();
        let Some(talk) = &mut self.talk else {
            return;
        };
        let is_click = mouse.kind == MouseEventKind::Down(MouseButton::Left);
        if is_click && talk.is_open() {
            talk.type_to_agent();
        }
        let is_release = mouse.kind == MouseEventKind::Up(MouseButton::Left);
        if is_release && typing && talk.agent_has_the_mouse() {
            talk.released_at = Some(self.clock);
        }
        if let Some(bytes) = moused(talk.parser.screen_mut(), mouse, area, typing) {
            self.type_bytes(bytes, false);
        }
    }
}

pub(crate) fn size_of(area: Rect) -> Option<TerminalSize> {
    Some(TerminalSize {
        rows: NonZeroU16::new(area.height)?,
        cols: NonZeroU16::new(area.width)?,
    })
}

#[cfg(test)]
mod tests;
