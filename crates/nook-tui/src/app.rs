//! The state of the UI. It does no I/O: messages and keys go in, and a drawing
//! reads what it needs.

use std::collections::BTreeSet;
use std::time::SystemTime;

use nook_core::project::ProjectName;
use nook_core::protocol::Response;
use nook_core::subscription::{LiveTasks, TaskOverview};
use nook_core::task::{TaskId, TaskState};
use ratatui::layout::{Position, Rect};

use crate::asker::Ask;
use crate::card::{reason, waits_on_pull_request};
use crate::closed::{Closed, ClosedHits, closed_tasks};
use crate::details::{Details, Looked};
use crate::dialog::DialogHits;
use crate::field::Field;
use crate::form::Form;
use crate::form_view::FormHits;
use crate::parts::{ButtonHits, Look};
use crate::reader::{Read, Results, Wanted};
use crate::session::Command;
use crate::talk::{Decided, Talk, TalkHits};
use crate::terminal::Keyboard;
use crate::text::fold;
use crate::theme::{Hue, Theme};

/// The width from which the board has four columns. Below it, there is one
/// list.
const BOARD_WIDTH: u16 = 100;

/// What the daemon thread tells the UI.
#[derive(Debug)]
pub(crate) enum Update {
    /// A message of the subscription.
    Message(Response),
    /// The connection is lost, and why.
    Lost(String),
    /// The daemon belongs to another version of nook, and will not be tried
    /// again.
    OtherVersion,
}

/// How the UI stands with the daemon.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Link {
    /// The first connection is made, and no task has come yet.
    Connecting,
    /// The tasks are up to date.
    Live,
    /// The connection was lost, for this reason. The tasks may be out of date.
    Lost(String),
    /// The daemon runs another version of nook.
    OtherVersion,
}

/// The four groups of tasks that the board shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Group {
    Queued,
    Working,
    NeedsYou,
    Ready,
}

impl Group {
    /// From left to right on the board.
    pub(crate) const COLUMNS: [Self; 4] =
        [Self::Queued, Self::Working, Self::NeedsYou, Self::Ready];
    /// From top to bottom in the list, and in the order of the keys that go
    /// through all tasks.
    pub(crate) const LIST: [Self; 4] = [Self::NeedsYou, Self::Working, Self::Queued, Self::Ready];

    /// The group of a task, or `None` for a task that is not on the board. A task that
    /// passed needs the user as long as its pull request does.
    pub(crate) fn of(overview: &TaskOverview) -> Option<Self> {
        match overview.task.state {
            TaskState::Queued => Some(Self::Queued),
            TaskState::Preparing | TaskState::Running | TaskState::Verifying => Some(Self::Working),
            TaskState::NeedsReview | TaskState::Failed | TaskState::Error => Some(Self::NeedsYou),
            TaskState::Passed if !overview.pull_request_problems().is_empty() => {
                Some(Self::NeedsYou)
            }
            TaskState::Passed => Some(Self::Ready),
            TaskState::Cleaned | TaskState::Dropped | TaskState::Merged => None,
        }
    }

    pub(crate) fn title(self) -> &'static str {
        match self {
            Self::Queued => "Queued",
            Self::Working => "Working",
            Self::NeedsYou => "Needs you",
            Self::Ready => "Ready",
        }
    }

    pub(crate) fn hue(self) -> Hue {
        match self {
            Self::Queued => Hue::Dim,
            Self::Working => Hue::Blue,
            Self::NeedsYou => Hue::Yellow,
            Self::Ready => Hue::Green,
        }
    }

    pub(crate) fn column(self) -> usize {
        match self {
            Self::Queued => 0,
            Self::Working => 1,
            Self::NeedsYou => 2,
            Self::Ready => 3,
        }
    }
}

/// The tasks of the board in their groups, in the order they are shown.
#[derive(Debug, Default)]
pub(crate) struct Board {
    columns: [Vec<TaskId>; 4],
    /// How many tasks are closed, so that they are not on the board.
    pub(crate) closed: usize,
}

impl Board {
    pub(crate) fn new(live: &LiveTasks) -> Self {
        let mut board = Self::default();
        let mut needs_you: Vec<&TaskOverview> = Vec::new();
        for overview in live.tasks() {
            match Group::of(overview) {
                Some(Group::NeedsYou) => needs_you.push(overview),
                Some(group) => board.columns[group.column()].push(overview.task.id),
                None => board.closed += 1,
            }
        }
        // The tasks come by ascending ID. The ones that wait for a slot start
        // in that order, and every other group shows the newest first.
        for group in [Group::Working, Group::Ready] {
            board.columns[group.column()].reverse();
        }
        // What only waits for a decision comes first, a pull request that needs
        // the user among it, then what failed a gate, and then what went wrong.
        needs_you.sort_by_key(|overview| {
            let is_decision =
                overview.task.state == TaskState::NeedsReview || waits_on_pull_request(overview);
            (
                !is_decision,
                overview.task.state == TaskState::Error,
                std::cmp::Reverse(overview.task.id),
            )
        });
        board.columns[Group::NeedsYou.column()] = needs_you
            .into_iter()
            .map(|overview| overview.task.id)
            .collect();
        board
    }

    pub(crate) fn column(&self, group: Group) -> &[TaskId] {
        &self.columns[group.column()]
    }

    /// The tasks in the order of the list.
    pub(crate) fn in_list_order(&self) -> Vec<TaskId> {
        Group::LIST
            .into_iter()
            .flat_map(|group| self.column(group).iter().copied())
            .collect()
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.columns.iter().all(Vec::is_empty)
    }

    /// The group of a task and its place in the group.
    pub(crate) fn position(&self, id: TaskId) -> Option<(Group, usize)> {
        Group::COLUMNS.into_iter().find_map(|group| {
            self.column(group)
                .iter()
                .position(|&other| other == id)
                .map(|index| (group, index))
        })
    }

    /// The task that a person sees first: the first that needs them, else the
    /// first of the list.
    fn first(&self) -> Option<TaskId> {
        self.in_list_order().first().copied()
    }

    /// The place that is now where `anchor` was: that place of the group, or
    /// the last one of it. If the group has no task, it is in the next group
    /// of the list that has some, and else in the nearest one before.
    fn near(&self, (group, index): (Group, usize)) -> Option<(Group, usize)> {
        let at = Group::LIST.iter().position(|&other| other == group)?;
        (0..Group::LIST.len())
            .flat_map(|distance| [at.checked_add(distance), at.checked_sub(distance)])
            .flatten()
            .filter_map(|at| Group::LIST.get(at).copied())
            .find_map(|group| {
                let last = self.column(group).len().checked_sub(1)?;
                Some((group, index.min(last)))
            })
    }
}

/// The key that was pressed to ask whether to leave.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LeaveKey {
    Q,
    CtrlC,
}

/// What the end of the screen shows. It is one thing at a time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Bottom {
    /// The keys that work now.
    Keys,
    /// A message, until the next key.
    Message(String),
    /// What went wrong, until the next key.
    Wrong(String),
    /// The question whether to leave, which the same key answers.
    Leave(LeaveKey),
    /// The field for finding a task, or something in the text of the details.
    Find(Field),
    /// The field for a command.
    Command(Field),
}

/// How the tasks are laid out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Layout {
    Columns,
    List,
}

impl Layout {
    pub(crate) fn for_width(width: u16) -> Self {
        if width >= BOARD_WIDTH {
            Self::Columns
        } else {
            Self::List
        }
    }
}

/// Where things were drawn the last time, for the mouse.
#[derive(Debug, Default)]
pub(crate) struct Hits {
    /// A card, or a row of the list, and its task.
    pub(crate) cards: Vec<(Rect, TaskId)>,
    /// A whole column.
    pub(crate) columns: Vec<(Rect, Group)>,
    /// The area of the list.
    pub(crate) list: Option<Rect>,
    /// The buttons, with their keys.
    pub(crate) buttons: ButtonHits,
    /// The list of the closed tasks, if it is open.
    pub(crate) closed: Option<ClosedHits>,
    /// The details, if they are open.
    pub(crate) dialog: Option<DialogHits>,
    /// The conversation, if one is open.
    pub(crate) talk: Option<TalkHits>,
    /// The dialog that asks before something is done, if one is open.
    pub(crate) form: Option<FormHits>,
    /// The list of what can be done, if it is open: its frame, and the rows that
    /// can be chosen, with their places among all of them.
    pub(crate) menu: Option<(Rect, Vec<(Rect, usize)>)>,
}

/// The results of the selected task, which the box under the board shows. They are
/// read for this one task, so nothing has to be sent for all the others.
#[derive(Debug)]
struct Glance {
    task: TaskId,
    /// Another number when they have to be read again.
    revision: u64,
    /// What was read last, if anything was.
    results: Option<Results>,
    /// Why the results could not be read the last time.
    failure: Option<String>,
    /// Whether the last event of the task is in what was read last.
    is_current: bool,
}

#[derive(Debug)]
pub(crate) struct App {
    /// The name of the project.
    pub(crate) label: String,
    pub(crate) project: ProjectName,
    pub(crate) link: Link,
    pub(crate) live: LiveTasks,
    pub(crate) selected: Option<TaskId>,
    /// Where the selected task was in its group, to choose the task that takes
    /// its place if it leaves the board.
    anchor: Option<(Group, usize)>,
    /// The first card that is shown of each column.
    pub(crate) scroll: [usize; 4],
    /// The first row that is shown of the list.
    pub(crate) list_scroll: usize,
    glance: Option<Glance>,
    /// The list of the closed tasks, if it is open over the board.
    pub(crate) closed: Option<Closed>,
    /// The details that are open over the board, or over that list.
    pub(crate) details: Option<Details>,
    pub(crate) looked: Looked,
    /// The conversation that is open in place of the details of its task, which are
    /// behind it.
    pub(crate) talk: Option<Talk>,
    pub(crate) decided: Decided,
    /// The tasks about which the daemon was asked to start a conversation, until it
    /// answers.
    pub(crate) starting: BTreeSet<TaskId>,
    /// What has to be done to the terminal of the agent, until it is done.
    pub(crate) to_session: Vec<Command>,
    /// The dialog that asks before something is done, over everything else.
    pub(crate) form: Option<Form>,
    /// The list of what can be done, with the place of the chosen entry.
    pub(crate) menu: Option<usize>,
    /// What the asking thread has to do, until it is given to it.
    pub(crate) asks: Vec<Ask>,
    /// The task to choose once it is on the board, which the user has just created or
    /// taken back.
    pub(crate) follow: Option<TaskId>,
    /// Whether the conversation of that task is to be opened.
    pub(crate) follow_talks: bool,
    /// The last number that was given to something that has to be read or asked.
    last_number: u64,
    pub(crate) bottom: Bottom,
    /// What [`Self::bottom`] shows once no field is open there.
    pub(crate) later: Option<Bottom>,
    /// The task that was chosen when `:` was pressed.
    pub(crate) command_for: Option<TaskId>,
    /// What the last search looked for, as it was typed.
    pub(crate) search: Option<String>,
    pub(crate) layout: Layout,
    pub(crate) hits: Hits,
    pub(crate) leave: bool,
    pub(crate) theme: Theme,
    pub(crate) keyboard: Keyboard,
    /// Where the pointer of the mouse is, once it was seen.
    pub(crate) pointer: Option<Position>,
    /// The time of what happens now.
    pub(crate) clock: SystemTime,
}

impl App {
    pub(crate) fn new(label: &str, project: ProjectName, theme: Theme) -> Self {
        Self {
            label: label.to_owned(),
            project,
            link: Link::Connecting,
            live: LiveTasks::default(),
            selected: None,
            anchor: None,
            scroll: [0; 4],
            list_scroll: 0,
            glance: None,
            closed: None,
            details: None,
            looked: Looked::new(),
            talk: None,
            decided: Decided::new(),
            to_session: Vec::new(),
            form: None,
            menu: None,
            asks: Vec::new(),
            follow: None,
            follow_talks: false,
            starting: BTreeSet::new(),
            last_number: 0,
            bottom: Bottom::Keys,
            later: None,
            command_for: None,
            search: None,
            layout: Layout::Columns,
            hits: Hits::default(),
            leave: false,
            theme,
            keyboard: Keyboard::Plain,
            pointer: None,
            clock: SystemTime::now(),
        }
    }

    /// How things are drawn that only a dialog or the list of keys can cover.
    /// What is behind one of them cannot be clicked.
    pub(crate) fn look(&self) -> Look {
        let is_covered = self.form.is_some() || self.menu.is_some();
        Look {
            pointer: self.pointer.filter(|_| !is_covered),
            ..self.look_on_top()
        }
    }

    /// How things are drawn that nothing covers.
    pub(crate) fn look_on_top(&self) -> Look {
        Look {
            theme: self.theme,
            pointer: self.pointer,
        }
    }

    pub(crate) fn board(&self) -> Board {
        Board::new(&self.live)
    }

    /// Takes in what the daemon thread tells.
    pub(crate) fn daemon(&mut self, update: Update) {
        match update {
            Update::Message(Response::Error { message, .. }) => self.link = Link::Lost(message),
            Update::Message(message) => {
                if matches!(message, Response::Snapshot { .. }) {
                    self.link = Link::Live;
                }
                let is_about = |task| match &message {
                    Response::Snapshot { .. } => true,
                    Response::Event(recorded) => recorded.task == task,
                    _ => false,
                };
                let number = self.next_number();
                if let Some(details) = &mut self.details
                    && is_about(details.task)
                {
                    details.outdated(number);
                }
                if let Some(glance) = &mut self.glance
                    && is_about(glance.task)
                {
                    glance.revision = number;
                    glance.is_current = false;
                }
                self.live.apply(message);
            }
            Update::Lost(reason) => self.link = Link::Lost(reason),
            Update::OtherVersion => self.link = Link::OtherVersion,
        }
        self.sync();
    }

    /// Takes in what the reader has read.
    pub(crate) fn read(&mut self, read: Read) {
        if let Read::Results {
            task,
            revision,
            results,
        } = &read
            && let Some(glance) = &mut self.glance
            && glance.task == *task
        {
            match results {
                Ok(results) => {
                    glance.results = Some((**results).clone());
                    glance.failure = None;
                }
                Err(failure) => glance.failure = Some(failure.clone()),
            }
            glance.is_current = *revision == glance.revision;
        }
        if let Some(details) = &mut self.details {
            match read {
                Read::Results {
                    task,
                    revision,
                    results,
                } if task == details.task => {
                    details.take_results(revision, results);
                }
                Read::Results { .. } => {}
                Read::Text { reading, text } => details.take_text(reading, text),
            }
        }
        self.settle_details();
    }

    /// What the reader has to read: for the open details, or else for a dialog or
    /// the box under the board, which the list does not have.
    pub(crate) fn wanted(&self) -> Option<Wanted> {
        if let Some(details) = &self.details {
            let mut wanted = details.wanted();
            if self.talk.is_some() {
                // The text is not shown.
                (wanted.source, wanted.grows) = (None, false);
            }
            return Some(wanted);
        }
        let glance = self.glance.as_ref();
        glance
            .filter(|_| self.layout == Layout::Columns || self.form.is_some())
            .map(|glance| Wanted {
                task: glance.task,
                revision: glance.revision,
                reading: 0,
                source: None,
                grows: false,
            })
    }

    /// The results of the selected task, once they were read.
    pub(crate) fn glance(&self) -> Option<&Results> {
        self.glance
            .as_ref()
            .filter(|glance| self.selected == Some(glance.task))
            .and_then(|glance| glance.results.as_ref())
    }

    /// The results of `task`, or why there are none, if they were read since its
    /// last event.
    pub(crate) fn known_at_a_glance(&self, task: TaskId) -> Option<Result<&Results, &str>> {
        let glance = self.glance.as_ref();
        let glance = glance.filter(|glance| glance.task == task && glance.is_current)?;
        match (&glance.failure, &glance.results) {
            (Some(failure), _) => Some(Err(failure)),
            (None, results) => results.as_ref().map(Ok),
        }
    }

    /// Makes the glance that of the task that a dialog is about, or else that of
    /// the selected one.
    fn look_at_selected(&mut self) {
        let about = self.form.as_ref().and_then(Form::task).or(self.selected);
        if self.glance.as_ref().map(|glance| glance.task) != about {
            let revision = self.next_number();
            self.glance = about.map(|task| Glance {
                task,
                revision,
                results: None,
                failure: None,
                is_current: false,
            });
        }
    }

    /// Which results `known` gives for `task`.
    pub(crate) fn known_revision(&self, task: TaskId) -> Option<u64> {
        match &self.details {
            Some(details) if details.task == task => Some(details.revision),
            _ => self.glance.as_ref().map(|glance| glance.revision),
        }
    }

    pub(crate) fn next_number(&mut self) -> u64 {
        self.last_number += 1;
        self.last_number
    }

    /// Opens the details of the chosen task, unless they are open.
    pub(crate) fn open_details(&mut self) {
        let Some(id) = self.chosen() else {
            return;
        };
        if self.details.as_ref().is_none_or(|open| open.task != id) {
            let number = self.next_number();
            let read = self.glance.as_ref().filter(|glance| glance.task == id);
            self.details = Some(match read {
                // Nothing that is there already is read again.
                Some(Glance {
                    revision,
                    results: Some(results),
                    failure: None,
                    is_current: true,
                    ..
                }) => {
                    let mut details = Details::new(id, *revision);
                    details.take_results(*revision, Ok(Box::new(results.clone())));
                    details
                }
                _ => Details::new(id, number),
            });
        }
    }

    /// Makes the open details fit what was read and what is chosen.
    pub(crate) fn settle_details(&mut self) {
        self.look_at_selected();
        let number = self.next_number();
        if let Some(details) = &mut self.details {
            details.settle(number);
            details.note_looked(&mut self.looked);
        }
    }

    /// Makes the selection fit the tasks: the task is followed wherever it
    /// goes, and if it leaves the board, the task at its place is chosen. The
    /// details of a task that is gone are closed.
    pub(crate) fn sync(&mut self) {
        if let Some(details) = &self.details
            && self.live.task(details.task).is_none()
        {
            self.details = None;
            self.close_talk();
        }
        let is_open = |id: &TaskId| {
            let overview = self.live.task(*id);
            overview.is_some_and(|overview| !overview.task.state.is_closed())
        };
        if let Some(id) = self.follow.filter(is_open) {
            self.follow = None;
            self.select(id);
            if std::mem::take(&mut self.follow_talks) {
                self.open_talk(id);
            }
        }
        self.keep_a_selection();
        self.keep_a_closed_selection();
        self.look_at_selected();
    }

    fn keep_a_selection(&mut self) {
        let board = self.board();
        if let Some(position) = self.selected.and_then(|id| board.position(id)) {
            self.anchor = Some(position);
            return;
        }
        let chosen = match self.anchor {
            Some(anchor) => board
                .near(anchor)
                .map(|(group, index)| board.column(group)[index]),
            None => board.first(),
        };
        self.selected = chosen;
        self.anchor = chosen.and_then(|id| board.position(id));
    }

    pub(crate) fn select(&mut self, id: TaskId) {
        self.selected = Some(id);
        self.anchor = self.board().position(id);
    }

    /// The selected task.
    pub(crate) fn selected_task(&self) -> Option<&TaskOverview> {
        self.selected.and_then(|id| self.live.task(id))
    }

    /// Selects the task `steps` places on in the column of the selected one,
    /// or in the list. It stops at the ends.
    pub(crate) fn step(&mut self, steps: isize) {
        let board = self.board();
        let Some((group, _)) = self.selected.and_then(|id| board.position(id)) else {
            self.sync();
            return;
        };
        let order = match self.layout {
            Layout::Columns => board.column(group).to_vec(),
            Layout::List => board.in_list_order(),
        };
        if let Some(index) = self
            .selected
            .and_then(|id| order.iter().position(|&o| o == id))
        {
            let last = order.len() - 1;
            let target = index.saturating_add_signed(steps).min(last);
            self.select(order[target]);
        }
    }

    /// Selects a task in the next column to the left or the right that is not
    /// empty, at the same place or the last one there. The list has no columns.
    pub(crate) fn sideways(&mut self, to_the_right: bool) {
        if self.layout == Layout::List {
            return;
        }
        let board = self.board();
        let Some((group, index)) = self.selected.and_then(|id| board.position(id)) else {
            self.sync();
            return;
        };
        let columns = &Group::COLUMNS;
        let from = group.column();
        let candidates: Vec<Group> = if to_the_right {
            columns[from + 1..].to_vec()
        } else {
            columns[..from].iter().rev().copied().collect()
        };
        let target = candidates
            .into_iter()
            .find(|&candidate| !board.column(candidate).is_empty());
        if let Some(target) = target {
            let column = board.column(target);
            self.select(column[index.min(column.len() - 1)]);
        }
    }

    /// Selects the next task that needs the user, after the selected one,
    /// going round. Says so if there is none.
    pub(crate) fn next_that_needs_you(&mut self, forward: bool) {
        let board = self.board();
        let needs = board.column(Group::NeedsYou);
        let Some(last) = needs.len().checked_sub(1) else {
            self.bottom = Bottom::Message("No task needs you.".to_owned());
            return;
        };
        let at = self
            .selected
            .and_then(|id| needs.iter().position(|&o| o == id));
        let target = match (at, forward) {
            (Some(at), true) => (at + 1) % (last + 1),
            (Some(at), false) => (at + last) % (last + 1),
            (None, true) => 0,
            (None, false) => last,
        };
        self.select(needs[target]);
    }

    /// Selects the next task of the board, or of the list of the closed ones if that
    /// is open, that has `text` in its number, its prompt, its reason, or its branch,
    /// after the selected one and going round. Says so if there is none. Forms of a
    /// text that [`fold`] makes the same match.
    pub(crate) fn find(&mut self, text: &str, forward: bool) {
        let needle = fold(text);
        let order = match &self.closed {
            Some(_) => {
                let tasks = closed_tasks(&self.live).into_iter();
                tasks.map(|overview| overview.task.id).collect()
            }
            None => self.board().in_list_order(),
        };
        let from = self
            .chosen()
            .and_then(|id| order.iter().position(|&o| o == id));
        let len = order.len();
        let found = (1..=len)
            .map(|offset| match (from, forward) {
                (Some(from), true) => (from + offset) % len,
                (Some(from), false) => (from + len - offset % len) % len,
                (None, true) => offset - 1,
                (None, false) => len - offset,
            })
            .map(|index| order[index])
            .find(|&id| {
                self.live
                    .task(id)
                    .is_some_and(|overview| contains(overview, &needle, self.clock))
            });
        match found {
            Some(id) if self.closed.is_some() => self.select_closed(id),
            Some(id) => self.select(id),
            None => {
                self.bottom = Bottom::Wrong(format!("No task has \"{text}\" in it."));
            }
        }
    }
}

/// Whether the number, the prompt, the reason (as it is shown, and as it was
/// recorded), or the branch of the task has `needle`, which is folded, in it.
fn contains(overview: &TaskOverview, needle: &str, now: SystemTime) -> bool {
    let has = |text: &str| fold(text).contains(needle);
    has(&overview.task.id.to_string())
        || has(&reason(overview, now))
        || has(&overview.task.reason)
        || has(&overview.task.branch)
        || overview.prompt.as_deref().is_some_and(has)
}

#[cfg(test)]
mod tests {
    use nook_core::pull_request::{PullRequestCheckOutcome, PullRequestState, ReviewVerdict};
    use nook_core::subscription::TaskOverview;
    use nook_core::task::{TaskId, TaskState};
    use ratatui::crossterm::event::{Event, KeyCode};

    use super::{Board, Group};
    use crate::fixtures::{
        app, conflicting, github, in_state, observe, put, render, task, text, with_check,
        with_review, with_status,
    };
    use crate::theme::Scheme;

    fn ids(board: &Board, group: Group) -> Vec<u64> {
        board.column(group).iter().map(|id| id.get()).collect()
    }

    fn mixed() -> Vec<TaskOverview> {
        let asks = with_review(github(), "mika", ReviewVerdict::ChangesRequested, false);
        let failed = with_check(github(), "test", PullRequestCheckOutcome::Failed);
        let runs = with_check(github(), "lint", PullRequestCheckOutcome::Running);
        vec![
            task(1, TaskState::Failed, "test: exit code 1", 60),
            task(2, TaskState::Error, "agent: exit code 1", 60),
            task(3, TaskState::NeedsReview, "a signal", 60),
            with_status(4, asks, 60),
            with_status(5, conflicting(github(), None), 60),
            with_status(6, runs, 60),
            with_status(7, in_state(github(), PullRequestState::Merged), 60),
            task(8, TaskState::Passed, "every check passed", 60),
            task(9, TaskState::Running, "setup finished", 60),
            with_status(10, failed, 60),
            TaskOverview {
                previous_state: Some(TaskState::Passed),
                ..task(11, TaskState::Merged, "PR #38", 86400)
            },
        ]
    }

    #[test]
    fn a_pull_request_that_needs_the_user_sorts_with_the_decisions_before_what_failed() {
        let app = app(Scheme::Plain, mixed());

        let board = app.board();

        // The decisions of the user come first, the newest first, then what failed,
        // and then what went wrong.
        assert_eq!(ids(&board, Group::NeedsYou), [10, 7, 5, 4, 3, 1, 2]);
        assert_eq!(ids(&board, Group::Ready), [8, 6]);
        assert_eq!(ids(&board, Group::Working), [9]);
        // A merged task is not on the board.
        assert_eq!(board.closed, 1);
    }

    #[test]
    fn the_head_counts_a_pull_request_that_needs_the_user_and_tab_reaches_it() {
        let mut app = app(Scheme::Plain, mixed());
        let screen = text(&render(&mut app, 120, 34));

        assert!(
            screen.lines().next().unwrap().contains("7 need you"),
            "{screen}"
        );
        assert!(
            screen.lines().next().unwrap().contains("1 closed"),
            "{screen}"
        );

        let mut reached = Vec::new();
        for _ in 0..7 {
            app.event(Event::Key(KeyCode::Tab.into()));
            reached.push(app.selected.unwrap().get());
        }
        assert_eq!(reached, [7, 5, 4, 3, 1, 2, 10]);
    }

    #[test]
    fn a_problem_that_goes_away_brings_the_task_back_to_ready_and_the_choice_follows() {
        let asks = with_review(github(), "mika", ReviewVerdict::ChangesRequested, false);
        let mut app = app(
            Scheme::Plain,
            vec![
                task(1, TaskState::NeedsReview, "a signal", 60),
                with_status(2, asks, 60),
                task(3, TaskState::Passed, "every check passed", 60),
            ],
        );
        render(&mut app, 120, 34);
        app.select(TaskId::new(2).unwrap());
        assert_eq!(
            app.board().position(app.selected.unwrap()).unwrap().0,
            Group::NeedsYou
        );

        // The agent answered, and Nook pushed.
        let answered = with_review(github(), "mika", ReviewVerdict::ChangesRequested, true);
        observe(&mut app, 2, answered);

        assert_eq!(app.selected, TaskId::new(2));
        let board = app.board();
        assert_eq!(
            board.position(TaskId::new(2).unwrap()).unwrap().0,
            Group::Ready
        );
        assert_eq!(ids(&board, Group::NeedsYou), [1]);
        let screen = text(&render(&mut app, 120, 34));
        assert!(screen.contains("1 need you"), "{screen}");

        // And it comes back when the reviewer asks again.
        let again = with_review(
            with_review(github(), "mika", ReviewVerdict::ChangesRequested, true),
            "lee",
            ReviewVerdict::ChangesRequested,
            false,
        );
        observe(&mut app, 2, again);

        assert_eq!(app.selected, TaskId::new(2));
        assert_eq!(ids(&app.board(), Group::NeedsYou), [2, 1]);
    }

    #[test]
    fn a_merged_task_leaves_the_board_without_a_key_press() {
        let passed = with_status(2, github(), 60);
        let mut app = app(
            Scheme::Plain,
            vec![task(1, TaskState::Failed, "f", 1), passed.clone()],
        );
        render(&mut app, 120, 34);
        app.select(TaskId::new(2).unwrap());

        put(
            &mut app,
            TaskOverview {
                task: task(2, TaskState::Merged, "PR #40", 1).task,
                previous_state: Some(TaskState::Passed),
                ..passed
            },
        );

        assert_eq!(ids(&app.board(), Group::Ready), Vec::<u64>::new());
        assert_eq!(app.board().closed, 1);
        // What was chosen moves to the task that is left.
        assert_eq!(app.selected, TaskId::new(1));
    }
}
