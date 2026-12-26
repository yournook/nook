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
use ratatui::crossterm::event::{
    Event, KeyCode, KeyEventKind, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use ratatui::layout::Rect;
use vt100::{MouseProtocolMode, Parser};

use crate::action::{Action, allows};
use crate::app::{App, Bottom, Layout, Link, waits_for_you};
use crate::asker::{Ask, Then};
use crate::clipboard::FromAgent;
use crate::encode;
use crate::input::LETTER_HINT;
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
const COPIES_WITHIN: Duration = Duration::from_secs(1);

/// What `f` does: what ends, and what follows. The same happens when the agent exits.
pub(crate) const END: &str = "end talk, run gates";

/// The conversations that the user marked as decided, each with the task and the
/// time at which its agent started.
pub(crate) type Decided = BTreeSet<(TaskId, SystemTime)>;

/// How long to wait before a lost way to the agent is tried again.
const AGAIN_AFTER: Duration = Duration::from_secs(2);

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

/// A small button that opens the conversation of the task or starts one.
pub(crate) fn button(overview: &Task) -> Option<Button> {
    let name = if is_open(overview) {
        "go on talking"
    } else if can_start(overview) {
        "talk"
    } else {
        return None;
    };
    Some(Button::new(KeyCode::Char('i'), "i", name))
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
) -> Vec<Button> {
    let mut all: Vec<Button> = actions.iter().map(|it| it.button(overview)).collect();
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
        let screen = self.parser.screen_mut();
        let at = screen.scrollback().saturating_add_signed(rows);
        screen.set_scrollback(at);
    }

    /// Moves the screen: an agent that has the whole screen gets arrows, as from
    /// other terminals.
    fn wheel(&mut self, up: bool) -> Option<Vec<u8>> {
        let screen = self.parser.screen();
        if screen.alternate_screen() {
            let code = if up { KeyCode::Up } else { KeyCode::Down };
            return Some(encode::key(code.into(), screen).repeat(WHEEL_ROWS));
        }
        let rows = isize::try_from(WHEEL_ROWS).unwrap_or(1);
        self.scroll_terminal(if up { rows } else { -rows });
        None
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

fn empty_terminal() -> Parser<FromAgent> {
    let TerminalSize { rows, cols } = TerminalSize::DEFAULT;
    Parser::new_with_callbacks(rows, cols, SCROLLBACK, FromAgent::default())
}

fn is_within(since: Option<SystemTime>, time: Duration, now: SystemTime) -> bool {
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
            && !matches!(self.bottom, Bottom::Find(_) | Bottom::Command(_))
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
            self.bottom = Bottom::Wrong(match state {
                TaskState::Error => {
                    format!("The worktree of task {id} was never ready. T runs it again.")
                }
                TaskState::Cleaned => format!("Task {id} is {state}, so its worktree is gone."),
                TaskState::Merged => format!("Task {id} was merged, so its worktree is gone."),
                TaskState::Dropped => {
                    format!(
                        "Task {id} is {state}, so its worktree is gone. t resumes it, T retries it."
                    )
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
            || matches!(self.bottom, Bottom::Find(_) | Bottom::Command(_))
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
                    let says = warns.unwrap_or_else(|| Bottom::Message(waits_for_you(id)));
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
            self.bottom = Bottom::Message(format!(
                "The agent of task {} is still there. i goes on talking.",
                talk.task
            ));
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
        if !self.types_to_the_agent() {
            return false;
        }
        let Some(talk) = &mut self.talk else {
            return false;
        };
        match event {
            Event::Key(key) if key.kind != KeyEventKind::Release => {
                talk.released_at = None;
                self.bottom = Bottom::Keys;
                if *key == control('g') {
                    talk.phase = Phase::Beside;
                    return true;
                }
                let is_control = key.modifiers.contains(KeyModifiers::CONTROL);
                if is_control && matches!(key.code, KeyCode::Char(char) if !char.is_ascii()) {
                    // With exact keys, `ctrl+g` on a Russian keyboard is a letter of
                    // its script.
                    self.bottom = Bottom::Wrong(LETTER_HINT.to_owned());
                    return true;
                }
                if key.code == KeyCode::Char('c') && key.modifiers == KeyModifiers::CONTROL {
                    let hint = "ctrl+c went to the agent. ctrl+g stops typing.";
                    self.bottom = Bottom::Message(hint.to_owned());
                }
                let bytes = encode::key(*key, talk.parser.screen());
                let is_message = key.code == KeyCode::Enter && key.modifiers.is_empty();
                self.type_bytes(bytes, is_message);
            }
            Event::Paste(text) => {
                talk.released_at = None;
                self.bottom = Bottom::Keys;
                let screen = talk.parser.screen();
                let bytes = encode::paste(text, screen);
                // Each line is sent at once if the agent does not know what a paste is.
                let is_message = !screen.bracketed_paste() && bytes.contains(&b'\r');
                self.type_bytes(bytes, is_message);
            }
            Event::Mouse(_) => return false,
            Event::Key(_) | Event::FocusGained | Event::FocusLost | Event::Resize(..) => {}
        }
        true
    }

    /// Does what `ctrl` with `code` does in the conversation.
    pub(crate) fn talk_control(&mut self, code: KeyCode) {
        let Some(talk) = &mut self.talk else {
            return;
        };
        // Both parts have the same height.
        let half = talk.size.map_or(0, |size| size.rows.get() / 2);
        let half = isize::try_from(half).unwrap_or(1);
        let part = talk.part(self.layout);
        match code {
            KeyCode::Char('u') => talk.scroll(part, -half),
            KeyCode::Char('d') => talk.scroll(part, half),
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

    /// Does what the key `code` does in the conversation.
    pub(crate) fn talk_key(&mut self, code: KeyCode) {
        let Some(talk) = &mut self.talk else {
            return;
        };
        let runs = talk.is_open();
        let part = talk.part(self.layout);
        match code {
            KeyCode::Char('q') | KeyCode::Esc => self.leave_talk(),
            KeyCode::Char('k') | KeyCode::Up => talk.scroll(part, -1),
            KeyCode::Char('j') | KeyCode::Down => talk.scroll(part, 1),
            // The second `g` of `g g` changes nothing.
            KeyCode::Char('g') | KeyCode::Home => talk.go_to_end(part, false),
            KeyCode::Char('G') | KeyCode::End => talk.go_to_end(part, true),
            KeyCode::Char('d') => {
                talk.chosen = Some(part.other());
            }
            KeyCode::Char('i') | KeyCode::Enter if runs => talk.type_to_agent(),
            KeyCode::Char('a') if runs => {
                let id = talk.task;
                let overview = self.spaces.shown().live.task(id);
                let decided = overview.is_some_and(|it| self.is_decided(it));
                self.set_decided(id, !decided);
            }
            KeyCode::Char('f') if runs => self.finish_talk(),
            // The conversation opens by itself, or ends already. Only after the end is `f` the
            // key of a fix.
            KeyCode::Char('i' | 'f') if talk.phase != Phase::Ended => {}
            // There is no text to look through.
            KeyCode::Char('/') => {}
            code => self.common_key(code),
        }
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
        if let Some(talk) = &mut self.talk {
            talk.scroll(Part::Changes, rows);
        }
    }

    /// Gives the changes the keys, also while the user types.
    pub(crate) fn choose_changes(&mut self) {
        if let Some(talk) = &mut self.talk {
            talk.chosen = Some(Part::Changes);
            if talk.phase == Phase::Typing {
                talk.phase = Phase::Beside;
            }
        }
    }

    /// Does what `mouse` does over the terminal of the agent, which is drawn in `area`.
    pub(crate) fn terminal_mouse(&mut self, mouse: MouseEvent, area: Rect) {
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
        let at = (mouse.column - area.x, mouse.row - area.y);
        let bytes = if typing {
            encode::mouse(mouse.kind, mouse.modifiers, at, talk.parser.screen())
        } else {
            None
        };
        let bytes = bytes.or_else(|| match mouse.kind {
            MouseEventKind::ScrollUp => talk.wheel(true),
            MouseEventKind::ScrollDown => talk.wheel(false),
            _ => None,
        });
        if let Some(bytes) = bytes.filter(|_| typing) {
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
mod tests {
    use crate::asker::{Then, Want};
    use std::time::{Duration, SystemTime};

    use nook_core::protocol::{Request, Response};
    use nook_core::task::{Task, TaskId, TaskState};
    use nook_core::terminal::TerminalSize;
    use nook_core::transition::{Trigger, transitions};
    use ratatui::crossterm::event::{
        Event, KeyCode, KeyEvent, KeyEventKind, MouseButton, MouseEventKind,
    };

    use super::{AGAIN_AFTER, Answered, Phase, SessionOutput, control};
    use crate::action::Action;
    use crate::app::{App, Bottom, Link};
    use crate::asker::Ask;
    use crate::fixtures::*;
    use crate::form::Purpose;
    use crate::select::Place;
    use crate::session::{Command, Update, What};
    use crate::theme::Scheme;
    use crate::ui::Does;
    use nook_core::changes::{Change, ChangesSoFar};

    const SIZE: (u16, u16) = (120, 34);

    fn interactive(overview: Task) -> Task {
        Task {
            interactive: true,
            ..overview
        }
    }

    /// The board with the interactive task 5, whose agent runs, and others.
    fn board() -> App {
        let running = interactive(task(5, TaskState::Running, "setup finished", 60));
        let failed = task(6, TaskState::Failed, "test: exit code 101", 60);
        let mut app = app(Scheme::Plain, vec![running, failed]);
        render(&mut app, SIZE.0, SIZE.1);
        app
    }

    /// The conversation of task 5, whose agent has printed `output`.
    fn talk(output: &str) -> App {
        let mut app = board();
        talk_to(&mut app, 5, SIZE, output.as_bytes());
        app
    }

    /// What the agent was sent since the last call.
    fn typed(app: &mut App) -> Vec<u8> {
        let commands = app.to_session.drain(..);
        let bytes = commands.filter_map(|command| match command {
            Command::Type(bytes) => Some(bytes),
            _ => None,
        });
        bytes.flatten().collect()
    }

    fn is_typing(app: &App) -> bool {
        app.talk.as_ref().unwrap().phase == Phase::Typing
    }

    /// The row of the screen that says where the conversation stands, at the time
    /// `at`.
    fn status(app: &mut App, at: SystemTime) -> String {
        let terminal = render_at(app, at, SIZE);
        let screen = text(terminal.backend().buffer());
        screen.lines().nth(4).unwrap().to_owned()
    }

    #[test]
    fn every_key_reaches_the_agent_but_the_first_ctrl_g() {
        let mut keys: Vec<KeyEvent> = (' '..='~').map(|char| KeyCode::Char(char).into()).collect();
        keys.extend(('a'..='z').filter(|&letter| letter != 'g').map(control));
        keys.extend(
            [
                KeyCode::Enter,
                KeyCode::Esc,
                KeyCode::Tab,
                KeyCode::BackTab,
                KeyCode::Backspace,
                KeyCode::Delete,
                KeyCode::Insert,
                KeyCode::Up,
                KeyCode::Down,
                KeyCode::Left,
                KeyCode::Right,
                KeyCode::Home,
                KeyCode::End,
                KeyCode::PageUp,
                KeyCode::PageDown,
            ]
            .map(KeyEvent::from),
        );
        keys.extend((1..=12).map(|number| KeyEvent::from(KeyCode::F(number))));
        let mut app = talk("ready");
        for key in keys {
            // One that is held is sent again and again.
            for kind in [KeyEventKind::Press, KeyEventKind::Repeat] {
                press(&mut app, KeyEvent { kind, ..key });
                assert!(!typed(&mut app).is_empty(), "{key:?}");
                assert!(is_typing(&app) && !app.leave, "{key:?}");
                assert!(app.form.is_none() && app.menu.is_none(), "{key:?}");
            }
        }

        press(&mut app, control('g'));
        assert_eq!(typed(&mut app), b"");
        assert!(!is_typing(&app));
        press(&mut app, control('g'));
        assert_eq!(typed(&mut app), b"\x07");
        assert!(is_typing(&app));
    }

    #[test]
    fn ctrl_c_goes_to_the_agent_and_asks_to_leave_only_while_not_typing() {
        let mut app = talk("ready");

        press(&mut app, control('c'));
        press(&mut app, control('c'));
        assert_eq!(typed(&mut app), b"\x03\x03");
        assert!(!app.leave);

        press(&mut app, control('g'));
        press(&mut app, control('c'));
        assert!(matches!(app.bottom, Bottom::Leave(_)));
        assert_eq!(typed(&mut app), b"");
    }

    #[test]
    fn the_key_to_stop_typing_is_always_shown_while_typing() {
        for size in [SIZE, (80, 24)] {
            let mut app = board();
            talk_to(&mut app, 5, size, b"ready");
            press(&mut app, control('c'));
            assert!(text(&render(&mut app, size.0, size.1)).contains("ctrl+g stop typing"));

            press(&mut app, control('g'));
            let shown = text(&render(&mut app, size.0, size.1));
            assert!(
                shown.contains("i type") && shown.contains("q back"),
                "{shown}"
            );
        }
    }

    #[test]
    fn a_letter_of_another_script_with_ctrl_is_not_typed() {
        let mut app = talk("ready");

        // What a terminal with exact keys reports for `ctrl+g` on a Russian keyboard.
        press(&mut app, control('п'));

        assert_eq!(typed(&mut app), b"");
        assert!(matches!(&app.bottom, Bottom::Wrong(hint) if hint.contains("English")));
        // As text it is like any other.
        press(&mut app, KeyCode::Char('п'));
        assert_eq!(typed(&mut app), "п".as_bytes());
    }

    #[test]
    fn a_new_message_makes_a_decided_conversation_undecided() {
        let mut app = talk("ready");
        let later = now() + Duration::from_mins(1);
        assert!(status(&mut app, later).contains("? undecided"));

        press(&mut app, control('g'));
        press(&mut app, KeyCode::Char('a'));
        assert!(status(&mut app, later).contains("✓ decided"));

        // It stays so after leaving, and while something is typed but not sent.
        press(&mut app, KeyCode::Char('q'));
        talk_to(&mut app, 5, SIZE, b"ready");
        press(&mut app, KeyCode::Char('x'));
        assert!(status(&mut app, later).contains("✓ decided"));

        press(&mut app, KeyCode::Enter);
        assert!(status(&mut app, later).contains("⠋ working"));
        let quiet = later + Duration::from_secs(2);
        assert!(status(&mut app, quiet).contains("? undecided"));
    }

    #[test]
    fn the_user_can_take_back_that_it_is_decided_and_another_run_is_not() {
        let mut app = talk("ready");
        let later = now() + Duration::from_mins(1);
        press(&mut app, control('g'));
        press(&mut app, KeyCode::Char('a'));
        press(&mut app, KeyCode::Char('a'));
        assert!(status(&mut app, later).contains("? undecided"));

        press(&mut app, KeyCode::Char('a'));
        press(&mut app, KeyCode::Char('q'));
        put(
            &mut app,
            interactive(task(5, TaskState::Running, "setup finished", 1)),
        );
        talk_to(&mut app, 5, SIZE, b"ready");
        assert!(status(&mut app, later).contains("? undecided"));
    }

    #[test]
    fn the_agent_works_from_a_message_until_it_is_quiet() {
        let mut app = talk("ready");
        // So that the mark is the same at every time.
        app.has_motion = false;
        let start = now() + Duration::from_mins(1);
        assert!(status(&mut app, start).contains("? undecided"));

        // The echo of what is typed is no work.
        press(&mut app, KeyCode::Char('x'));
        let echo = start + Duration::from_millis(250);
        app.clock = echo;
        print(&mut app, "x");
        assert!(status(&mut app, echo).contains("? undecided"));

        press(&mut app, KeyCode::Enter);
        for second in 1..5 {
            let at = start + Duration::from_secs(second);
            assert!(status(&mut app, at).contains("▸ working"), "{second}");
            print(&mut app, ".");
        }
        let quiet = start + Duration::from_secs(6);
        assert!(status(&mut app, quiet).contains("? undecided"));

        // It can also begin by itself.
        print(&mut app, "a job has ended");
        assert!(status(&mut app, quiet).contains("▸ working"));
    }

    /// What the daemon is told to be known in each question about the changes.
    fn questions(app: &mut App) -> Vec<Option<u64>> {
        let asks = app.asks.drain(..);
        asks.filter_map(|ask| match ask {
            Ask {
                want: Want::Daemon(request),
                then: Then::Changes { .. },
            } => {
                let Request::ShowChanges {
                    project,
                    task,
                    known,
                } = *request
                else {
                    panic!("{request:?}");
                };
                assert_eq!((project.as_str(), task), ("app", id(5)));
                Some(known)
            }
            _ => None,
        })
        .collect()
    }

    /// This many changed files, with `lines` new lines in each.
    fn changes(files: u64, lines: u64) -> ChangesSoFar {
        let patch = numbered("+line", lines);
        let file = |number| so_far(&format!("file-{number}"), Change::Added, (lines, 0), &patch);
        ChangesSoFar {
            files: (1..=files).map(file).collect(),
            total: files,
        }
    }

    fn answer(app: &mut App, answer: Answered) {
        let number = app.talk.as_ref().unwrap().number;
        app.changes_answered(number, answer);
    }

    /// The whole screen.
    fn shown(app: &mut App, size: (u16, u16)) -> String {
        text(&render(app, size.0, size.1))
    }

    #[test]
    fn the_changes_are_asked_for_again_and_again_without_a_key() {
        let mut app = talk("ready");
        let mut at = now() + Duration::from_mins(1);
        status(&mut app, at);
        assert_eq!(questions(&mut app), [None]);
        status(&mut app, at + Duration::from_secs(9));
        assert_eq!(questions(&mut app), [], "one question at a time");
        assert!(shown(&mut app, SIZE).contains("Reading the changes…"));

        let failure = Err("git has failed".to_owned());
        for (answered, said, title, known) in [
            (
                Ok((1, Some(changes(0, 0)))),
                "nothing changed yet",
                "0 files",
                Some(1),
            ),
            (
                Ok((2, Some(changes(1, 1)))),
                "1 file changed",
                "1 file",
                Some(2),
            ),
            (Ok((3, None)), "1 file changed", "1 file", Some(3)),
            (
                Ok((4, Some(changes(3, 1)))),
                "3 files changed",
                "3 files",
                Some(4),
            ),
            (failure, "", "", Some(4)),
            (
                Ok((6, Some(changes(2, 1)))),
                "2 files changed",
                "2 files",
                Some(6),
            ),
        ] {
            app.clock = at;
            answer(&mut app, answered.clone());
            let row = status(&mut app, at);
            let turn = if said.is_empty() {
                "your turn  ".to_owned()
            } else {
                format!("your turn, {said}  ")
            };
            assert!(row.contains(&turn), "{row}");
            assert_eq!(questions(&mut app), [], "{said}: not at once");
            let screen = text(render_at(&mut app, at, SIZE).backend().buffer());
            assert!(
                screen.contains(format!("changes so far  {title}").trim_end()),
                "{screen}"
            );
            assert_eq!(screen.contains("git has failed"), answered.is_err());

            at += Duration::from_secs(1);
            status(&mut app, at);
            assert_eq!(questions(&mut app), [known], "{said}");
        }
    }

    #[test]
    fn the_changes_are_asked_for_until_the_gates_have_run_and_stay_there() {
        let mut app = talk("ready");
        answer(&mut app, Ok((1, Some(changes(2, 1)))));
        tell(&mut app, What::Message(Response::SessionEnded));
        put(&mut app, interactive(verifying(5, (2, 4, "lint"), 1)));
        app.asks.clear();
        let later = now() + Duration::from_mins(1);
        status(&mut app, later);
        assert_eq!(questions(&mut app), [Some(1)]);

        put(
            &mut app,
            interactive(task(5, TaskState::Failed, "lint: exit code 1", 1)),
        );
        answer(&mut app, Err("no session runs".to_owned()));
        status(&mut app, later + Duration::from_mins(1));

        assert_eq!(questions(&mut app), []);
        let screen = shown(&mut app, SIZE);
        assert!(
            screen.contains("changes  2 files") && screen.contains("A file-1  +1"),
            "{screen}"
        );
        assert!(!screen.contains("no session runs"), "{screen}");
    }

    #[test]
    fn d_shows_the_changes_in_place_of_the_agent_on_a_narrow_screen() {
        const NARROW: (u16, u16) = (80, 24);
        let mut app = board();
        talk_to(&mut app, 5, NARROW, b"ready");
        answer(&mut app, Ok((1, Some(changes(1, 1)))));
        let screen = shown(&mut app, NARROW);
        assert!(
            screen.contains("ready") && !screen.contains("file-1"),
            "{screen}"
        );

        // While the user types, it is a letter like any other.
        press(&mut app, KeyCode::Char('d'));
        assert_eq!(typed(&mut app), b"d");
        press(&mut app, control('g'));
        press(&mut app, KeyCode::Char('d'));
        let screen = shown(&mut app, NARROW);
        assert!(
            !screen.contains("ready") && screen.contains("A file-1  +1"),
            "{screen}"
        );
        assert_eq!(app.to_session, [], "the agent keeps its size");
        press(&mut app, KeyCode::Char('d'));
        assert!(shown(&mut app, NARROW).contains("ready"));

        // Whoever types sees where.
        press(&mut app, KeyCode::Char('d'));
        press(&mut app, KeyCode::Char('i'));
        assert!(is_typing(&app));
        assert!(shown(&mut app, NARROW).contains("ready"));
    }

    #[test]
    fn the_keys_and_the_wheel_scroll_the_part_they_belong_to() {
        let mut app = talk("");
        let lines = numbered("printed", 99).replace('\n', "\r\n");
        print(&mut app, lines.trim_end());
        answer(&mut app, Ok((1, Some(changes(1, 99)))));
        let sees = |app: &mut App, terminal: &str, changes: &str| {
            let screen = shown(app, SIZE);
            assert!(
                screen.contains(&format!("{terminal} ")),
                "{terminal}: {screen}"
            );
            assert!(
                screen.contains(&format!("{changes} ")),
                "{changes}: {screen}"
            );
        };
        sees(&mut app, "printed 99", "A file-1  +99");

        press(&mut app, control('g'));
        press(&mut app, KeyCode::Char('G'));
        sees(&mut app, "printed 99", "+line 99");
        press(&mut app, KeyCode::Char('g'));
        press(&mut app, KeyCode::Char('g'));
        sees(&mut app, "printed 99", "A file-1  +99");
        press(&mut app, control('d'));
        sees(&mut app, "printed 99", "+line 30");
        press(&mut app, control('u'));
        press(&mut app, KeyCode::Char('d'));
        press(&mut app, KeyCode::Char('g'));
        sees(&mut app, "printed 1", "A file-1  +99");
        press(&mut app, KeyCode::Char('G'));
        sees(&mut app, "printed 99", "A file-1  +99");

        // The wheel also works while the user types, and a click on the changes stops it.
        press(&mut app, KeyCode::Char('i'));
        let area = app.hits.place(&Does::Changes).unwrap();
        let at = (area.x + 2, area.y + 2);
        for _ in 0..9 {
            mouse(&mut app, MouseEventKind::ScrollDown, at);
        }
        sees(&mut app, "printed 99", "+line 40");
        assert!(is_typing(&app));
        mouse(&mut app, MouseEventKind::Down(MouseButton::Left), at);
        assert!(!is_typing(&app));
        assert_eq!(typed(&mut app), b"");
        press(&mut app, KeyCode::Char('G'));
        sees(&mut app, "printed 99", "+line 99");
    }

    #[test]
    fn leaving_closes_the_way_to_the_agent_and_going_back_opens_another() {
        let mut app = talk("the first screen");
        let first = app.talk.as_ref().unwrap().number;

        press(&mut app, control('g'));
        press(&mut app, KeyCode::Char('q'));

        assert_eq!(app.to_session, [Command::Close]);
        assert!(app.talk.is_none() && app.details.is_some());
        let said = "The agent of task 5 is still there. i goes on talking.";
        assert_eq!(app.bottom, Bottom::Message(said.to_owned()));

        press(&mut app, KeyCode::Char('i'));
        talk_to(&mut app, 5, SIZE, b"the whole recording");
        // What was still on its way from before does not count.
        let what = What::Message(Response::SessionEnded);
        app.session(Update {
            number: first,
            what,
        });
        assert!(is_typing(&app));
        let shown = text(&render(&mut app, SIZE.0, SIZE.1));
        assert!(shown.contains("the whole recording"));
        assert!(!shown.contains("the first screen"));
    }

    #[test]
    fn the_agent_gets_the_size_of_the_area_where_it_is_drawn() {
        let mut app = talk("ready");
        for size in [(80, 24), (200, 60), (200, 60)] {
            render(&mut app, size.0, size.1);
            let area = app.hits.text(Place::Agent).unwrap();
            let expected = TerminalSize {
                rows: area.height.try_into().unwrap(),
                cols: area.width.try_into().unwrap(),
            };
            let given = std::mem::take(&mut app.to_session);
            let is_new =
                app.talk.as_ref().unwrap().parser.screen().size() != (expected.rows, expected.cols);
            let wanted = is_new.then_some(Command::Resize(expected));
            assert_eq!(given, Vec::from_iter(wanted), "{size:?}");
            tell(&mut app, What::Message(Response::SessionResized(expected)));
        }
        // No size at all is not given to it.
        render(&mut app, 3, 2);
        assert_eq!(app.to_session, []);
    }

    #[test]
    fn finishing_asks_the_daemon_once_and_says_why_it_was_refused() {
        let mut app = talk("ready");
        app.asks.clear();
        press(&mut app, control('g'));
        press(&mut app, KeyCode::Char('f'));
        press(&mut app, KeyCode::Char('f'));
        // The second one is not the key of a fix, which would be refused.
        assert_eq!(app.bottom, Bottom::Keys);

        let number = app.talk.as_ref().unwrap().number;
        let asks = std::mem::take(&mut app.asks);
        let [
            Ask {
                want: Want::Daemon(request),
                then: Then::Finished { talk },
            },
        ] = &asks[..]
        else {
            panic!("{asks:?}");
        };
        assert_eq!(*talk, number);
        let expected = Request::FinishSession {
            project: "app".parse().unwrap(),
            task: id(5),
        };
        assert_eq!(**request, expected);
        assert!(status(&mut app, now()).contains("⠋ the session ends"));

        app.finish_answered(number, Err("the daemon does not run".to_owned()));
        assert!(matches!(&app.bottom, Bottom::Wrong(why) if why.contains("does not run")));
        press(&mut app, KeyCode::Char('f'));
        assert!(app.asks.iter().any(|ask| matches!(
            ask,
            Ask {
                then: Then::Finished { .. },
                ..
            }
        )));
    }

    #[test]
    fn after_the_agent_has_exited_the_checks_and_the_result_are_shown() {
        let mut app = talk("bye");
        tell(&mut app, What::Message(Response::SessionEnded));
        let shown = status(&mut app, now());
        assert!(shown.contains("⠋ the session ends"), "{shown}");
        put(&mut app, interactive(verifying(5, (2, 4, "lint"), 1)));

        let shown = text(&render(&mut app, SIZE.0, SIZE.1));
        assert!(
            shown.contains("⠋ the gates run  gate 2 of 4: lint"),
            "{shown}"
        );
        assert!(shown.contains("the conversation has ended"), "{shown}");
        assert!(shown.contains("bye"), "what it printed last stays: {shown}");
        press(&mut app, KeyCode::Char('i'));
        assert!(matches!(&app.bottom, Bottom::Wrong(why) if why.contains("has ended")));
        assert_eq!(typed(&mut app), b"");

        let failed = interactive(task(5, TaskState::Failed, "lint: exit code 1", 1));
        put(&mut app, failed.clone());
        give_results(&mut app, results(&failed));
        let shown = text(&render(&mut app, SIZE.0, SIZE.1));
        assert!(shown.contains("✗ failed  lint: exit code 1"), "{shown}");
        press(&mut app, KeyCode::Char('f'));
        let purpose = app.form.as_ref().map(|form| form.purpose);
        assert_eq!(purpose, Some(Purpose::Act(Action::Fix, id(5))));
        press(&mut app, KeyCode::Esc);
        // It no longer says that everything is decided.
        press(&mut app, KeyCode::Char('a'));
        let said = "Task 5 is failed, so it cannot be approved.";
        assert_eq!(app.bottom, Bottom::Wrong(said.to_owned()));
        press(&mut app, KeyCode::Char('i'));
        assert_eq!(started(&mut app), [id(5)], "another one can follow");
        press(&mut app, KeyCode::Char('q'));
        assert!(app.talk.is_none() && app.details.is_some());
        assert_eq!(app.bottom, Bottom::Keys);
    }

    #[test]
    fn a_lost_connection_is_said_and_takes_no_keys() {
        let mut app = talk("ready");
        tell(&mut app, What::Lost("the daemon does not run".to_owned()));

        assert!(matches!(&app.bottom, Bottom::Wrong(why) if why.contains("does not run")));
        press(&mut app, KeyCode::Char('x'));
        assert_eq!(typed(&mut app), b"");
    }

    /// The attempts to attach to the agent since the last call.
    fn opened(app: &mut App) -> usize {
        app.settle_talk();
        let commands = app.to_session.drain(..);
        commands
            .filter(|command| matches!(command, Command::Open { .. }))
            .count()
    }

    #[test]
    fn a_lost_agent_is_attached_again_and_no_key_becomes_one_of_the_ui() {
        let mut app = talk("ready");
        opened(&mut app);
        app.spaces.shown_mut().link = Link::Lost("gone".to_owned());
        tell(&mut app, What::Lost("gone".to_owned()));
        for key in ['q', 'n', ' ', 'D'] {
            press(&mut app, KeyCode::Char(key));
            assert_eq!(typed(&mut app), b"");
            assert!(is_typing(&app) && app.form.is_none() && app.menu.is_none());
            assert!(matches!(&app.bottom, Bottom::Wrong(why) if why.contains("did not get this")));
        }
        let shown = text(&render(&mut app, SIZE.0, SIZE.1));
        assert!(
            shown.contains("no way to the agent, trying again"),
            "{shown}"
        );
        assert!(!shown.contains("has ended"), "{shown}");

        let lost_at = app.clock;
        tell(&mut app, What::Lost("gone".to_owned()));
        app.clock = lost_at + AGAIN_AFTER;
        assert_eq!(opened(&mut app), 0, "the board has no daemon");
        app.spaces.shown_mut().link = Link::Live;
        app.clock = lost_at;
        assert_eq!(opened(&mut app), 0, "it is too early");
        app.clock = lost_at + AGAIN_AFTER;
        assert_eq!(opened(&mut app), 1);
        assert_eq!(opened(&mut app), 0, "one try at a time");
        tell(&mut app, What::Lost("still gone".to_owned()));
        app.clock += AGAIN_AFTER;
        assert_eq!(opened(&mut app), 1);

        let size = Response::SessionResized(TerminalSize::DEFAULT);
        tell(&mut app, What::Message(size));
        let bytes = b"hello".to_vec();
        let output = Response::SessionOutput(SessionOutput { bytes });
        tell(&mut app, What::Message(output));
        let printed = app.talk.as_ref().unwrap().parser.screen().contents();
        assert_eq!(printed.trim(), "hello", "nothing is there twice");
        let shown = text(&render(&mut app, SIZE.0, SIZE.1));
        assert!(!shown.contains("no way to the agent"), "{shown}");
        app.to_session.clear();
        press(&mut app, KeyCode::Char('q'));
        assert_eq!(typed(&mut app), b"q");
    }

    /// Draws the conversation on a screen of `size`. Returns the size of the area where the
    /// agent is drawn, and what was sent to the session.
    fn resize(app: &mut App, size: (u16, u16)) -> (TerminalSize, Vec<Command>) {
        app.to_session.clear();
        render(app, size.0, size.1);
        let area = app.hits.text(Place::Agent).unwrap();
        let area = super::size_of(area).unwrap();
        (area, std::mem::take(&mut app.to_session))
    }

    /// The size with which `commands` open the session, which is all that they do.
    fn opened_with(commands: &[Command]) -> TerminalSize {
        let [Command::Open { size, .. }] = commands else {
            panic!("{commands:?}");
        };
        *size
    }

    #[test]
    fn a_lost_agent_is_attached_again_after_a_resize_that_it_could_not_get() {
        for finishes in [false, true] {
            let mut app = board();
            app.spaces.shown_mut().select(id(5));
            app.talk_to_current();
            let (first, commands) = resize(&mut app, SIZE);
            assert_eq!(opened_with(&commands), first);
            if finishes {
                tell(&mut app, What::Message(Response::SessionResized(first)));
                press(&mut app, control('g'));
                press(&mut app, KeyCode::Char('f'));
            }
            // The agent has not started, or its session ends.
            let (second, commands) = resize(&mut app, (200, 60));
            assert_eq!(commands, [], "finishes: {finishes}");

            tell(&mut app, What::Lost("gone".to_owned()));
            app.clock += AGAIN_AFTER;
            app.settle_talk();

            assert_eq!(opened_with(&app.to_session), second, "finishes: {finishes}");
        }
    }

    #[test]
    fn a_resize_while_a_lost_agent_is_attached_again_reaches_it_afterwards() {
        let mut app = talk("ready");
        tell(&mut app, What::Lost("gone".to_owned()));
        let (_, commands) = resize(&mut app, (200, 60));
        assert_eq!(commands, [], "nobody would get it");
        app.clock += AGAIN_AFTER;
        app.settle_talk();
        let given = opened_with(&app.to_session);

        let (wanted, commands) = resize(&mut app, (100, 30));
        assert_ne!(wanted, given);
        assert_eq!(commands, [], "nobody would get it");
        tell(&mut app, What::Message(Response::SessionResized(given)));
        app.settle_talk();
        app.settle_talk();

        assert_eq!(app.to_session, [Command::Resize(wanted)], "once is enough");
    }

    #[test]
    fn a_conversation_that_ended_while_the_way_was_lost_has_ended() {
        let mut app = talk("ready");
        opened(&mut app);
        tell(&mut app, What::Lost("gone".to_owned()));
        let over = task(5, TaskState::Verifying, "the agent is done", 1);
        put(&mut app, interactive(over));
        app.clock += AGAIN_AFTER;
        assert_eq!(opened(&mut app), 0);
        assert_eq!(app.talk.as_ref().unwrap().phase, Phase::Ended);
    }

    /// The tasks about which the daemon was asked to start a conversation.
    fn started(app: &mut App) -> Vec<TaskId> {
        let asks = app.asks.drain(..);
        let tasks = asks.filter_map(|ask| match ask {
            Ask {
                want: Want::Daemon(request),
                then: Then::Started { task, .. },
            } => {
                let project = "app".parse().unwrap();
                assert_eq!(*request, Request::StartConversation { project, task });
                Some(task)
            }
            _ => None,
        });
        tasks.collect()
    }

    #[test]
    fn a_conversation_starts_about_each_stopped_task_and_about_no_other() {
        for state in states() {
            let stopped = transitions().any(|row| (row.0, row.1) == (Some(state), Trigger::Talk));
            // Cleaned tasks are not on the board, so their details are opened before.
            let mut app = app(Scheme::Plain, vec![task(6, TaskState::Running, "", 1)]);
            for size in [SIZE, (80, 24)] {
                render(&mut app, size.0, size.1);
                app.open_details();
                put(&mut app, task(6, state, "why", 60));
                render(&mut app, size.0, size.1);
                let has_button = app.hits.button(KeyCode::Char('i')).is_some();
                assert_eq!(has_button, stopped, "{state} at {size:?}");
            }

            press(&mut app, KeyCode::Char('i'));

            let asked: &[TaskId] = if stopped { &[id(6)] } else { &[] };
            assert_eq!(started(&mut app), asked, "{state}");
            assert_eq!(matches!(app.bottom, Bottom::Wrong(_)), !stopped, "{state}");
            assert!(app.talk.is_none());
        }
    }

    #[test]
    fn a_conversation_can_be_opened_before_its_agent_runs() {
        for state in [
            TaskState::Waiting,
            TaskState::Queued,
            TaskState::Preparing,
            TaskState::Running,
        ] {
            let overview = interactive(task(6, state, "why", 60));
            let mut app = app(Scheme::Plain, vec![overview]);
            render(&mut app, SIZE.0, SIZE.1);

            press(&mut app, KeyCode::Char('i'));

            let talk = app.talk.as_ref().map(|talk| talk.task);
            assert_eq!(talk, Some(id(6)), "{state}");
        }
    }

    #[test]
    fn the_conversation_opens_once_the_daemon_has_started_it() {
        let mut app = board();
        app.spaces.shown_mut().select(id(6));
        press(&mut app, KeyCode::Char('i'));
        press(&mut app, KeyCode::Char('i'));
        assert_eq!(started(&mut app), [id(6)], "once is enough");

        app.answered(answers::started(
            app.spaces.shown().project.clone(),
            id(6),
            Ok(()),
        ));

        assert_eq!(app.talk.as_ref().map(|talk| talk.task), Some(id(6)));
        put(&mut app, interactive(task(6, TaskState::Running, "", 0)));
        render(&mut app, SIZE.0, SIZE.1);
        let opened = app
            .to_session
            .drain(..)
            .any(|command| matches!(command, Command::Open { task, .. } if task == id(6)));
        assert!(opened);
    }

    #[test]
    fn who_starts_a_conversation_on_a_full_disk_is_told_wherever_they_are_then() {
        let short = "the disk of ~/.nook has 3.1 GB free, and min_free_disk is 5 GB";
        let reason = format!("a conversation needs no slot, although {short}");
        for is_elsewhere in [false, true] {
            let mut app = board();
            app.spaces.shown_mut().select(id(6));
            press(&mut app, KeyCode::Char('i'));
            if is_elsewhere {
                app.spaces.shown_mut().select(id(5));
            }
            let project = app.spaces.shown().project.clone();
            app.answered(answers::started_for(project, id(6), Ok(&reason)));

            let says = format!("Task 6 talks with you. But {short}.");
            assert_eq!(app.bottom, Bottom::Message(says));
            assert_eq!(app.talk.is_some(), !is_elsewhere);
            let screen = text(&render(&mut app, SIZE.0, SIZE.1));
            assert!(screen.contains("3.1 GB free"), "{screen}");
        }
    }

    #[test]
    fn a_refused_conversation_says_why_and_can_be_asked_for_again() {
        let mut app = board();
        app.spaces.shown_mut().select(id(6));
        press(&mut app, KeyCode::Char('i'));

        app.answered(answers::started(
            app.spaces.shown().project.clone(),
            id(6),
            Err("add `interactive_args`".to_owned()),
        ));

        assert!(app.talk.is_none());
        let said = "No conversation about task 6: add `interactive_args`";
        assert_eq!(app.bottom, Bottom::Wrong(said.to_owned()));
        started(&mut app);
        press(&mut app, KeyCode::Char('i'));
        assert_eq!(started(&mut app), [id(6)]);
    }

    #[test]
    fn a_conversation_does_not_open_over_what_the_user_does_meanwhile() {
        let start = |app: &mut App| {
            app.spaces.shown_mut().select(id(6));
            press(app, KeyCode::Char('i'));
        };
        let accept = |app: &mut App| {
            app.answered(answers::started(
                app.spaces.shown().project.clone(),
                id(6),
                Ok(()),
            ));
        };
        let said = "The agent of task 6 waits for you. i opens the conversation.";
        let said = Bottom::Message(said.to_owned());

        let mut app = board();
        start(&mut app);
        app.spaces.shown_mut().select(id(5));
        accept(&mut app);
        assert!(app.talk.is_none());
        assert_eq!(app.bottom, said);

        let mut app = board();
        start(&mut app);
        press(&mut app, KeyCode::Char('n'));
        accept(&mut app);
        assert!(app.talk.is_none() && app.form.is_some());
        assert_eq!(app.later, Some(said));
    }

    #[test]
    fn a_task_whose_worktree_was_never_ready_has_nothing_to_talk_about() {
        let bare = Task {
            previous_state: Some(TaskState::Preparing),
            ..task(6, TaskState::Error, "setup: exit code 1", 60)
        };
        let mut app = app(Scheme::Plain, vec![bare]);
        render(&mut app, SIZE.0, SIZE.1);

        press(&mut app, KeyCode::Char('i'));

        assert_eq!(started(&mut app), []);
        assert!(matches!(&app.bottom, Bottom::Wrong(why) if why.contains("never ready")));
    }

    #[test]
    fn a_task_without_a_worktree_has_nothing_to_talk_about() {
        for (state, said) in [
            (
                TaskState::Merged,
                "Task 6 was merged, so its worktree is gone.",
            ),
            (
                TaskState::Cleaned,
                "Task 6 is cleaned, so its worktree is gone.",
            ),
            (
                TaskState::Dropped,
                "Task 6 is dropped, so its worktree is gone. t resumes it, T retries it.",
            ),
        ] {
            let closed = Task {
                previous_state: Some(TaskState::Passed),
                ..task(6, state, "PR #38", 60)
            };
            let mut app = app(Scheme::Plain, vec![closed]);
            render(&mut app, SIZE.0, SIZE.1);
            press(&mut app, KeyCode::Char('v'));
            press(&mut app, KeyCode::Enter);

            press(&mut app, KeyCode::Char('i'));

            assert_eq!(started(&mut app), []);
            assert_eq!(app.bottom, Bottom::Wrong(said.to_owned()));
        }
    }

    #[test]
    fn the_mouse_goes_to_an_agent_that_asked_for_it_and_else_scrolls() {
        let mut app = talk("");
        render(&mut app, SIZE.0, SIZE.1);
        let area = app.hits.text(Place::Agent).unwrap();
        let at = (area.x + 2, area.y + 3);
        let click = MouseEventKind::Down(MouseButton::Left);

        // The oldest lines have scrolled away.
        print(&mut app, &"line\r\n".repeat(200));
        mouse(&mut app, MouseEventKind::ScrollUp, at);
        assert_eq!(typed(&mut app), b"");
        assert!(text(&render(&mut app, SIZE.0, SIZE.1)).contains("↓ 3 more"));
        // Typing goes back to the end.
        press(&mut app, KeyCode::Char('x'));
        assert!(!text(&render(&mut app, SIZE.0, SIZE.1)).contains("↓ 3 more"));
        typed(&mut app);

        // With a screen of its own there is nothing to scroll.
        print(&mut app, "\x1b[?1049h");
        mouse(&mut app, MouseEventKind::ScrollDown, at);
        assert_eq!(typed(&mut app), b"\x1b[B\x1b[B\x1b[B");

        print(&mut app, "\x1b[?1000h\x1b[?1006h");
        mouse(&mut app, click, at);
        mouse(&mut app, MouseEventKind::ScrollUp, at);
        assert_eq!(typed(&mut app), b"\x1b[<0;3;4M\x1b[<64;3;4M");

        // While the user does not type, a click only begins to.
        press(&mut app, control('g'));
        mouse(&mut app, click, at);
        assert_eq!(typed(&mut app), b"");
        assert!(is_typing(&app));
    }

    #[test]
    fn the_buttons_work_while_the_keys_go_to_the_agent() {
        let mut app = talk("ready");
        let click = |app: &mut App, key: KeyEvent| {
            render(app, SIZE.0, SIZE.1);
            let area = app.hits.button(key).unwrap();
            let at = (area.x, area.y);
            mouse(app, MouseEventKind::Down(MouseButton::Left), at);
        };

        click(&mut app, KeyCode::Char('a').into());
        let later = now() + Duration::from_mins(1);
        assert!(status(&mut app, later).contains("✓ decided"));
        assert!(is_typing(&app));
        click(&mut app, control('g'));
        assert!(!is_typing(&app));
        assert_eq!(typed(&mut app), b"");
    }

    #[test]
    fn the_screen_says_what_ends_and_what_follows() {
        for size in [SIZE, (80, 24)] {
            let mut app = board();
            talk_to(&mut app, 5, size, b"ready");
            let mut seen = Vec::new();
            let mut see = |app: &mut App, wanted: &str| {
                let screen = shown(app, size);
                assert!(screen.contains(wanted), "{size:?} {wanted}: {screen}");
                seen.push(screen);
            };
            see(&mut app, " type /exit end talk, run gates ");
            see(&mut app, "keys go to the agent");
            see(&mut app, "next: the gates");

            press(&mut app, control('g'));
            see(&mut app, " f end talk, run gates   q back ");
            press(&mut app, KeyCode::Char(' '));
            see(&mut app, " f         end talk, run gates ");
            press(&mut app, KeyCode::Esc);

            press(&mut app, KeyCode::Char('a'));
            let decided = shown(&mut app, size);
            let named = decided.matches(" f end talk, run gates ").count();
            assert_eq!(named, 2, "in the status and in the last row: {decided}");
            press(&mut app, KeyCode::Char('i'));
            see(&mut app, " ctrl+g f end talk, run gates ");

            seen.push(decided);
            for screen in seen {
                assert!(!screen.to_lowercase().contains("finish"), "{screen}");
            }
        }
    }

    #[test]
    fn a_click_on_what_to_type_ends_the_conversation() {
        for size in [SIZE, (80, 24)] {
            let mut app = board();
            talk_to(&mut app, 5, size, b"ready");
            let screen = shown(&mut app, size);
            let mut rows = screen.lines().zip(0..);
            let (before, row) = rows
                .find_map(|(line, row)| Some((line.split_once("/exit")?.0, row)))
                .unwrap();
            let column = u16::try_from(before.chars().count()).unwrap();
            app.asks.clear();

            let click = MouseEventKind::Down(MouseButton::Left);
            mouse(&mut app, click, (column, row));

            let asks = &app.asks;
            assert!(
                matches!(
                    asks[..],
                    [Ask {
                        then: Then::Finished { .. },
                        ..
                    }]
                ),
                "{asks:?}"
            );
            assert_eq!(typed(&mut app), b"");
        }
    }

    #[test]
    fn a_dialog_over_the_conversation_has_the_keys() {
        let mut app = talk("ready");
        press(&mut app, control('g'));
        press(&mut app, KeyCode::Char('s'));
        assert!(app.form.is_some());

        press(&mut app, control('g'));
        press(&mut app, KeyCode::Char('x'));
        app.event(Event::Paste("x".to_owned()));

        assert_eq!(typed(&mut app), b"");
        press(&mut app, KeyCode::Esc);
        assert!(app.form.is_none() && app.talk.is_some());
    }
}
