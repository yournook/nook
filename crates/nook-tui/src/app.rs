//! The state of the UI. It does no I/O: messages and keys go in, and a drawing
//! reads what it needs.

use std::path::PathBuf;
use std::time::{Duration, SystemTime};

use jiff::tz::TimeZone;
use nook_core::event::Event;
use nook_core::project::ProjectName;
use nook_core::protocol::{Response, TaskActivity};
use nook_core::subscription::{LiveTasks, TaskOverview};
use nook_core::task::{TaskId, TaskState};
use nook_core::usage::Usage;
use ratatui::layout::{Position, Rect};

use crate::asker::Ask;
use crate::card::{reason, waits_on_pull_request};
use crate::clipboard::Clipboard;
use crate::closed::{Closed, ClosedHits, closed_tasks};
use crate::details::Details;
use crate::dialog::DialogHits;
use crate::field::Field;
use crate::form::Form;
use crate::form_view::FormHits;
use crate::help::{HelpHits, Topic};
use crate::motion::Motion;
use crate::notify::Notifier;
use crate::number::{NumberDialog, NumberDialogHits, NumberHits};
use crate::parts::{ButtonHits, Look};
use crate::project_form::ProjectForm;
use crate::project_form_view::ProjectFormHits;
use crate::projects::{ProjectHits, ProjectList};
use crate::reader::{Read, Results, Wanted};
use crate::select::{Press, Selection};
use crate::session::Command;
use crate::space::{Spaces, ToFollow};
use crate::talk::{Talk, TalkHits};
use crate::terminal::Keyboard;
use crate::text::fold;
use crate::theme::{Hue, Theme};
use crate::usage::UsageHits;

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
    /// passed needs the user as long as its pull request does, and one that runs as long
    /// as its agent waits for them.
    pub(crate) fn of(overview: &TaskOverview) -> Option<Self> {
        match overview.task.state {
            TaskState::Queued => Some(Self::Queued),
            TaskState::Running if overview.task.waits_for_user() => Some(Self::NeedsYou),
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
    /// How many tasks have a slot. One whose agent waits for the user has it too.
    pub(crate) running: usize,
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
            if matches!(
                overview.task.state,
                TaskState::Preparing | TaskState::Running | TaskState::Verifying
            ) {
                board.running += 1;
            }
        }
        // The tasks come by ascending ID. The ones that wait for a slot start
        // in that order, and every other group shows the newest first.
        for group in [Group::Working, Group::Ready] {
            board.columns[group.column()].reverse();
        }
        // What only waits for a decision or an answer comes first, a pull request that
        // needs the user among it, then what failed a gate, and then what went wrong.
        needs_you.sort_by_key(|overview| {
            let waits = overview.task.state == TaskState::NeedsReview
                || overview.task.waits_for_user()
                || waits_on_pull_request(overview);
            (
                !waits,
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
    pub(crate) fn first(&self) -> Option<TaskId> {
        self.in_list_order().first().copied()
    }

    /// The place that is now where `anchor` was: that place of the group, or
    /// the last one of it. If the group has no task, it is in the next group
    /// of the list that has some, and else in the nearest one before.
    pub(crate) fn near(&self, (group, index): (Group, usize)) -> Option<(Group, usize)> {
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
    /// What the user can do next, what they wait for, or something to keep, until the
    /// next key.
    Message(String),
    /// What was done, until the next key or until its time is over. It was first drawn
    /// at `since`.
    Done {
        text: String,
        since: Option<SystemTime>,
    },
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
    /// The dialog about a project, if one is open.
    pub(crate) project_form: Option<ProjectFormHits>,
    /// The list of what can be done, if it is open: its frame, and the rows that
    /// can be chosen, with their places among all of them.
    pub(crate) menu: Option<(Rect, Vec<(Rect, usize)>)>,
    /// The help, if it is open.
    pub(crate) help: Option<HelpHits>,
    /// The dialog with the usage, if it is open.
    pub(crate) usage: Option<UsageHits>,
    /// The numbers that can be clicked, with what each of them names.
    pub(crate) numbers: NumberHits,
    /// The dialog about a pull request or an issue, if it is open.
    pub(crate) number: Option<NumberDialogHits>,
    /// The list of projects, if it is drawn.
    pub(crate) projects: ProjectHits,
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
    /// The projects, and which one has its board shown. What is below belongs to the
    /// shown one, or is not about a project.
    pub(crate) spaces: Spaces,
    /// The project that was shown before the list of projects got the keys. The
    /// list has them while this is set.
    pub(crate) choosing: Option<ProjectName>,
    /// How the list of projects is placed.
    pub(crate) projects: ProjectList,
    glance: Option<Glance>,
    /// The list of the closed tasks, if it is open over the board.
    pub(crate) closed: Option<Closed>,
    /// The details that are open over the board, or over that list.
    pub(crate) details: Option<Details>,
    /// The conversation that is open in place of the details of its task, which are
    /// behind it.
    pub(crate) talk: Option<Talk>,
    /// What has to be done to the terminal of the agent, until it is done.
    pub(crate) to_session: Vec<Command>,
    /// The dialog that asks before something is done, over everything else.
    pub(crate) form: Option<Form>,
    /// The dialog that adds, renames, or removes a project. It is never open
    /// together with [`Self::form`]. It is boxed, so that the state of the UI stays
    /// small.
    pub(crate) project_form: Option<Box<ProjectForm>>,
    /// The home directory, which the dialogs show as `~` and where they look for
    /// repositories.
    pub(crate) home: Option<PathBuf>,
    /// The folder of the repository in which the user started the UI, if it was not
    /// registered then. The dialog that adds a project offers it first.
    pub(crate) started_in: Option<PathBuf>,
    /// The project that [`Self::newly_open`] gave last.
    pub(crate) told_open: Option<ProjectName>,
    /// The spaces that have no thread yet that follows their projects, until the
    /// loop starts them.
    pub(crate) to_follow: Vec<ToFollow>,
    /// The list of what can be done, with the place of the chosen entry.
    pub(crate) menu: Option<usize>,
    /// The topic that the help shows, if it is open. It is over everything else, and
    /// what is behind it stays as it is.
    pub(crate) help: Option<Topic>,
    /// What the daemon knows of the usage of Claude Code, or `None` without a
    /// connection to it.
    pub(crate) usage: Option<Usage>,
    /// Whether the dialog with the usage is open, over everything else.
    pub(crate) shows_usage: bool,
    /// The dialog about a pull request or an issue, over everything else. It is boxed, so
    /// that the state of the UI stays small.
    pub(crate) number: Option<Box<NumberDialog>>,
    /// Where the user is, for the time of a reset.
    pub(crate) zone: TimeZone,
    /// What the asking thread has to do, until it is given to it.
    pub(crate) asks: Vec<Ask>,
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
    /// Whether the mark of what nook runs turns, as the user set it.
    pub(crate) has_motion: bool,
    /// How long after the last drawing such a mark turns, if one is on the screen.
    pub(crate) turns_in: Option<Duration>,
    /// What the user is told when a task begins to need them.
    pub(crate) notifier: Notifier,
    /// What is selected while the button of the mouse is held.
    pub(crate) selection: Option<Selection>,
    /// The last press that can select, for a double and a triple click.
    pub(crate) last_press: Option<Press>,
    pub(crate) clipboard: Clipboard,
}

impl App {
    pub(crate) fn new(spaces: Spaces, theme: Theme) -> Self {
        Self {
            spaces,
            choosing: None,
            projects: ProjectList::default(),
            glance: None,
            closed: None,
            details: None,
            talk: None,
            to_session: Vec::new(),
            form: None,
            project_form: None,
            home: None,
            started_in: None,
            told_open: None,
            to_follow: Vec::new(),
            menu: None,
            help: None,
            usage: None,
            shows_usage: false,
            number: None,
            zone: TimeZone::UTC,
            asks: Vec::new(),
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
            has_motion: true,
            turns_in: None,
            notifier: Notifier::default(),
            selection: None,
            last_press: None,
            clipboard: Clipboard::default(),
        }
    }

    /// Whether a dialog, the list of keys, the usage, or the help is over the screen.
    /// They take the keys, and what is behind them cannot be clicked.
    pub(crate) fn is_covered(&self) -> bool {
        self.has_dialog()
            || self.menu.is_some()
            || self.help.is_some()
            || self.shows_usage
            || self.number.is_some()
    }

    /// How things are drawn that only a dialog, the list of keys, or the help can
    /// cover.
    pub(crate) fn look(&self) -> Look {
        Look {
            pointer: self.pointer.filter(|_| !self.is_covered()),
            ..self.look_on_top()
        }
    }

    /// How things are drawn that nothing covers, or only the dialog about a pull request
    /// or an issue.
    pub(crate) fn look_on_top(&self) -> Look {
        Look {
            theme: self.theme,
            pointer: self.pointer.filter(|_| self.number.is_none()),
            motion: self.motion(),
        }
    }

    /// What moves in a drawing of now.
    pub(crate) fn motion(&self) -> Motion {
        Motion {
            now: self.clock,
            is_on: self.has_motion,
        }
    }

    /// Takes in what the daemon thread of the space `number` tells. An update for a
    /// space that is gone is ignored. One for a space that is not shown changes only
    /// that space.
    pub(crate) fn daemon(&mut self, number: u64, update: Update) {
        let is_shown = self.spaces.shown().number == number;
        if let Update::Message(message) = &update
            && is_shown
            && !matches!(message, Response::Error { .. })
        {
            let is_about = |task| match message {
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
        }
        let Some(space) = self.spaces.by_number_mut(number) else {
            return;
        };
        let project = space.project.clone();
        let mut begins_to_need_you = false;
        let talked = |id| space.live.task(id).is_some_and(|task| task.interactive);
        let on_screen = self.talk.as_ref().filter(|_| is_shown).map(|it| it.task);
        // What a snapshot shows already waited, or began to while nobody listened.
        let is_news = match &update {
            Update::Message(Response::Event(recorded)) => {
                !matches!(&recorded.event, Event::StateChanged(change)
                    if change.is_by_user(talked(recorded.task)))
            }
            // The user sees it.
            Update::Message(Response::Activity(TaskActivity { task, .. })) => {
                on_screen != Some(*task)
            }
            _ => false,
        };
        match update {
            Update::Message(Response::Error { message, .. }) => space.link = Link::Lost(message),
            Update::Message(message) => {
                if matches!(message, Response::Snapshot { .. }) {
                    space.link = Link::Live;
                }
                let tasks = space.apply(message);
                begins_to_need_you = !tasks.is_empty();
                if is_news {
                    self.notifier.add(number, tasks);
                }
            }
            Update::Lost(reason) => space.link = Link::Lost(reason),
            Update::OtherVersion => space.link = Link::OtherVersion,
        }
        if is_shown {
            self.sync();
        } else {
            // A conversation is only opened where the user is.
            space.sync();
        }
        if begins_to_need_you
            && !self.is_open(&project)
            && let Some(space) = self.spaces.by_project_mut(&project)
        {
            space.is_marked = true;
        }
    }

    /// Takes in what the reader has read. What it read for another project than the
    /// shown one is not wanted anymore.
    pub(crate) fn read(&mut self, read: Read) {
        let shown = &self.spaces.shown().project;
        if let Read::Results {
            project,
            task,
            revision,
            results,
        } = &read
            && project == shown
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
                    project,
                    task,
                    revision,
                    results,
                } if project == *shown && task == details.task => {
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
        let project = &self.spaces.shown().project;
        if let Some(details) = &self.details {
            let mut wanted = details.wanted(project.clone());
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
                project: project.clone(),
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
            .filter(|glance| self.spaces.shown().selected == Some(glance.task))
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
        let selected = self.spaces.shown().selected;
        let about = self.form.as_ref().and_then(Form::task).or(selected);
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
            details.note_looked(&mut self.spaces.shown_mut().looked);
        }
    }

    /// Makes the selection fit the tasks: the task is followed wherever it
    /// goes, and if it leaves the board, the task at its place is chosen. The
    /// details of a task that is gone are closed.
    pub(crate) fn sync(&mut self) {
        let space = self.spaces.shown();
        if let Some(details) = &self.details
            && space.live.task(details.task).is_none()
        {
            self.details = None;
            self.close_talk();
        }
        if let Some(open) = &self.number
            && self.about(&open.about).is_none()
        {
            self.number = None;
        }
        if let Some(id) = self.spaces.shown_mut().sync() {
            if self.list_has_keys() {
                // The conversation does not open over the list of projects.
                self.bottom = Bottom::Message(waits_for_you(id));
            } else {
                self.open_talk(id);
            }
        }
        self.keep_a_closed_selection();
        self.look_at_selected();
    }

    /// Shows the board of `project`. What is open over the board that was shown is
    /// closed, and the glance is made again. What is chosen and how far the board is
    /// scrolled stay with each project.
    pub(crate) fn show(&mut self, project: &ProjectName) {
        if self.spaces.shown().project == *project || self.spaces.by_project(project).is_none() {
            return;
        }
        self.leave_the_board();
        self.spaces.show(project);
        self.sync();
    }

    /// Closes what is open over the board of the shown project, and forgets what was
    /// read for it.
    pub(crate) fn leave_the_board(&mut self) {
        self.close_talk();
        self.details = None;
        self.closed = None;
        self.menu = None;
        self.command_for = None;
        self.search = None;
        if matches!(self.bottom, Bottom::Find(_) | Bottom::Command(_)) {
            self.bottom = Bottom::Keys;
        }
        // The dialogs are about a task of the board that is left.
        self.form = None;
        self.number = None;
        self.glance = None;
    }

    /// Selects the task `steps` places on in the column of the selected one,
    /// or in the list. It stops at the ends.
    pub(crate) fn step(&mut self, steps: isize) {
        let space = self.spaces.shown();
        let board = space.board();
        let Some((group, _)) = space.selected.and_then(|id| board.position(id)) else {
            self.sync();
            return;
        };
        let order = match self.layout {
            Layout::Columns => board.column(group).to_vec(),
            Layout::List => board.in_list_order(),
        };
        if let Some(index) = space
            .selected
            .and_then(|id| order.iter().position(|&o| o == id))
        {
            let last = order.len() - 1;
            let target = index.saturating_add_signed(steps).min(last);
            self.spaces.shown_mut().select(order[target]);
        }
    }

    /// Selects a task in the next column to the left or the right that is not
    /// empty, at the same place or the last one there. The list has no columns.
    /// Returns whether there was such a column.
    pub(crate) fn sideways(&mut self, to_the_right: bool) -> bool {
        if self.layout == Layout::List {
            return false;
        }
        let space = self.spaces.shown();
        let board = space.board();
        let Some((group, index)) = space.selected.and_then(|id| board.position(id)) else {
            self.sync();
            return false;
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
        let Some(target) = target else {
            return false;
        };
        let column = board.column(target);
        self.spaces
            .shown_mut()
            .select(column[index.min(column.len() - 1)]);
        true
    }

    /// Selects the next task that needs the user, after the selected one,
    /// going round. If none here does, the first of the next project that has one
    /// is chosen. Says so if there is none anywhere.
    pub(crate) fn next_that_needs_you(&mut self, forward: bool) {
        let space = self.spaces.shown();
        let board = space.board();
        let needs = board.column(Group::NeedsYou);
        let Some(last) = needs.len().checked_sub(1) else {
            if !self.go_to_a_project_that_needs_you(forward) {
                self.bottom = Bottom::done("No task needs you.");
            }
            return;
        };
        let at = space
            .selected
            .and_then(|id| needs.iter().position(|&o| o == id));
        let target = match (at, forward) {
            (Some(at), true) => (at + 1) % (last + 1),
            (Some(at), false) => (at + last) % (last + 1),
            (None, true) => 0,
            (None, false) => last,
        };
        self.spaces.shown_mut().select(needs[target]);
    }

    /// Selects the next task of the board, or of the list of the closed ones if that
    /// is open, that has `text` in its number, its prompt, its reason, or its branch,
    /// after the selected one and going round. Says so if there is none. Forms of a
    /// text that [`fold`] makes the same match.
    pub(crate) fn find(&mut self, text: &str, forward: bool) {
        let needle = fold(text);
        let order = match &self.closed {
            Some(_) => {
                let tasks = closed_tasks(&self.spaces.shown().live).into_iter();
                tasks.map(|overview| overview.task.id).collect()
            }
            None => self.spaces.shown().board().in_list_order(),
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
                self.spaces
                    .shown()
                    .live
                    .task(id)
                    .is_some_and(|overview| contains(overview, &needle, self.clock))
            });
        match found {
            Some(id) if self.closed.is_some() => self.select_closed(id),
            Some(id) => self.spaces.shown_mut().select(id),
            None => {
                self.bottom = Bottom::Wrong(format!("No task has \"{text}\" in it."));
            }
        }
    }
}

/// What is said about a conversation that was not opened.
pub(crate) fn waits_for_you(task: TaskId) -> String {
    format!("The agent of task {task} waits for you. i opens the conversation.")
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
    use std::time::UNIX_EPOCH;

    use nook_core::activity::Activity;
    use nook_core::event::{Event, RecordedEvent, StateChanged};
    use nook_core::project::ProjectName;
    use nook_core::protocol::{Response, Snapshot, TaskActivity};
    use nook_core::task::{TaskId, TaskState};
    use ratatui::crossterm::event::{Event as Key, KeyCode};

    use super::{App, Bottom, Link, Update};
    use crate::asker::{Answer, Ask};
    use crate::fixtures::{act, give_results, press_keys, results, spaces, task};
    use crate::form::Purpose;
    use crate::reader::Read;
    use crate::session::Command;
    use crate::theme::{Depth, Scheme, Theme};

    fn id(number: u64) -> TaskId {
        TaskId::new(number).unwrap()
    }

    fn name(name: &str) -> ProjectName {
        name.parse().unwrap()
    }

    /// The numbers of the spaces of `api` and `web`.
    const API: u64 = 1;
    const WEB: u64 = 2;

    /// An app with the projects `api` and `web`, `api` shown, and these tasks in
    /// each. `api` and `web` both have a task 1.
    fn two_projects(api: &[(u64, TaskState)], web: &[(u64, TaskState)]) -> App {
        let theme = Theme::new(Scheme::Plain, Depth::Exact);
        let mut app = App::new(spaces(&["api", "web"]), theme);
        for (number, tasks) in [(API, api), (WEB, web)] {
            let tasks = tasks
                .iter()
                .map(|&(id, state)| task(id, state, "reason", 1))
                .collect();
            app.daemon(
                number,
                Update::Message(Response::Snapshot(Snapshot { seq: 1, tasks })),
            );
        }
        app
    }

    fn tasks_of(app: &mut App, number: u64) -> Vec<(u64, TaskState)> {
        let space = app.spaces.by_number_mut(number).unwrap();
        let tasks = space.live.tasks();
        tasks.map(|it| (it.task.id.get(), it.task.state)).collect()
    }

    fn event(task: u64, to: TaskState) -> Update {
        Update::Message(Response::Event(Box::new(RecordedEvent {
            seq: 2,
            task: id(task),
            recorded_at: UNIX_EPOCH,
            event: Event::StateChanged(StateChanged {
                from: TaskState::Running,
                to,
                reason: "changed".to_owned(),
                decision: None,
                retry: None,
                interrupted: false,
                back_from: None,
                more_time: Vec::new(),
            }),
        })))
    }

    #[test]
    fn updates_of_two_projects_each_change_only_their_own_tasks() {
        let mut app = two_projects(
            &[(1, TaskState::Running)],
            &[(1, TaskState::NeedsReview), (2, TaskState::Queued)],
        );

        app.daemon(WEB, event(1, TaskState::Passed));

        assert_eq!(tasks_of(&mut app, API), [(1, TaskState::Running)]);
        let web = [(1, TaskState::Passed), (2, TaskState::Queued)];
        assert_eq!(tasks_of(&mut app, WEB), web);

        app.daemon(API, event(1, TaskState::NeedsReview));

        assert_eq!(tasks_of(&mut app, API), [(1, TaskState::NeedsReview)]);
        assert_eq!(tasks_of(&mut app, WEB), web);
    }

    #[test]
    fn an_update_for_a_project_that_is_not_shown_has_its_own_link_and_selection_and_leaves_the_rest()
     {
        let mut app = two_projects(&[(1, TaskState::Running)], &[]);
        app.bottom = Bottom::Message("kept".to_owned());
        app.open_details();
        assert_eq!(app.spaces.shown().selected, Some(id(1)));

        let web = [(3, TaskState::Passed), (4, TaskState::NeedsReview)];
        let tasks = web
            .map(|(number, state)| task(number, state, "r", 1))
            .to_vec();
        app.daemon(
            WEB,
            Update::Message(Response::Snapshot(Snapshot { seq: 2, tasks })),
        );
        app.daemon(WEB, Update::Lost("gone".to_owned()));

        let hidden = app.spaces.by_number_mut(WEB).unwrap();
        assert_eq!(hidden.link, Link::Lost("gone".to_owned()));
        assert_eq!(
            hidden.selected,
            Some(id(4)),
            "the first that needs the user"
        );
        assert_eq!(app.spaces.shown().link, Link::Live);
        assert_eq!(app.spaces.shown().selected, Some(id(1)));
        assert_eq!(app.details.as_ref().map(|it| it.task), Some(id(1)));
        assert_eq!(app.bottom, Bottom::Message("kept".to_owned()));
    }

    #[test]
    fn a_task_that_a_hidden_project_is_followed_to_is_chosen_there_and_its_conversation_is_not_opened()
     {
        let mut app = two_projects(&[(1, TaskState::Running)], &[(1, TaskState::Queued)]);
        let hidden = app.spaces.by_number_mut(WEB).unwrap();
        (hidden.follow, hidden.follow_talks) = (Some(id(3)), true);

        let tasks = [(1, TaskState::Queued), (3, TaskState::Queued)];
        let tasks = tasks
            .map(|(number, state)| task(number, state, "r", 1))
            .to_vec();
        app.daemon(
            WEB,
            Update::Message(Response::Snapshot(Snapshot { seq: 2, tasks })),
        );

        let hidden = app.spaces.by_number_mut(WEB).unwrap();
        assert_eq!(hidden.selected, Some(id(3)));
        assert_eq!((hidden.follow, hidden.follow_talks), (None, false));
        assert!(app.talk.is_none());
        assert!(app.details.is_none());
        assert_eq!(app.to_session, Vec::new());
    }

    #[test]
    fn an_event_of_task_1_in_a_hidden_project_does_not_outdate_the_open_details_of_task_1_in_the_shown_one()
     {
        let mut app = two_projects(&[(1, TaskState::NeedsReview)], &[(1, TaskState::Running)]);
        app.open_details();
        app.settle_details();
        let overview = app.spaces.shown().selected_task().unwrap().clone();
        give_results(&mut app, results(&overview));
        assert!(app.details.as_ref().unwrap().known().is_some());
        let revision = app.wanted().unwrap().revision;

        app.daemon(WEB, event(1, TaskState::Passed));

        assert!(
            app.details.as_ref().unwrap().known().is_some(),
            "the results are still up to date"
        );
        assert_eq!(app.wanted().unwrap().revision, revision);

        app.daemon(API, event(1, TaskState::Passed));

        assert!(app.details.as_ref().unwrap().known().is_none());
        assert_ne!(app.wanted().unwrap().revision, revision);
    }

    #[test]
    fn what_an_agent_prints_leaves_the_results_as_they_are_and_marks_a_hidden_project() {
        let mut app = two_projects(&[(1, TaskState::Running)], &[(1, TaskState::Running)]);
        app.open_details();
        app.settle_details();
        let revision = app.wanted().unwrap().revision;
        act(&mut app, 1, 0, false);
        assert_eq!(app.wanted().unwrap().revision, revision);

        for waits_for_user in [false, true] {
            let message = Response::Activity(TaskActivity {
                task: id(1),
                activity: Activity {
                    last_output: Some(UNIX_EPOCH),
                    waits_for_user,
                },
            });
            app.daemon(WEB, Update::Message(message));
            let web = app.spaces.by_number_mut(WEB).unwrap();
            assert_eq!(web.is_marked, waits_for_user);
        }
    }

    #[test]
    fn results_read_for_task_1_of_another_project_are_not_shown() {
        let mut app = two_projects(&[(1, TaskState::NeedsReview)], &[(1, TaskState::Passed)]);
        let wanted = app.wanted().unwrap();
        assert_eq!(wanted.project, name("api"));
        let overview = app.spaces.shown().selected_task().unwrap().clone();
        let results = results(&overview);
        let read = |project: &str, results| Read::Results {
            project: name(project),
            task: id(1),
            revision: wanted.revision,
            results: Ok(Box::new(results)),
        };

        app.read(read("web", results.clone()));
        assert!(app.glance().is_none());
        app.open_details();
        app.settle_details();
        let revision = app.wanted().unwrap().revision;
        let from_web = Read::Results {
            project: name("web"),
            task: id(1),
            revision,
            results: Ok(Box::new(results.clone())),
        };
        app.read(from_web);
        assert!(app.details.as_ref().unwrap().known().is_none());

        let from_api = Read::Results {
            project: name("api"),
            task: id(1),
            revision,
            results: Ok(Box::new(results)),
        };
        app.read(from_api);
        assert!(app.details.as_ref().unwrap().known().is_some());
    }

    #[test]
    fn what_the_reader_is_asked_for_names_the_shown_project() {
        let mut app = two_projects(&[(1, TaskState::NeedsReview)], &[(2, TaskState::Passed)]);
        assert_eq!(app.wanted().unwrap().project, name("api"));

        app.show(&name("web"));

        let wanted = app.wanted().unwrap();
        assert_eq!((wanted.project, wanted.task), (name("web"), id(2)));
    }

    #[test]
    fn a_switch_and_back_keeps_the_chosen_card_and_closes_the_details() {
        let api = [
            (1, TaskState::Running),
            (2, TaskState::Running),
            (3, TaskState::Queued),
        ];
        let mut app = two_projects(&api, &[(1, TaskState::Passed), (2, TaskState::Passed)]);
        app.spaces.shown_mut().select(id(2));
        app.open_details();
        app.open_talk(id(2));
        app.closed = Some(crate::closed::Closed::default());
        app.menu = Some(0);
        app.command_for = Some(id(2));
        app.to_session.clear();

        app.show(&name("web"));

        assert_eq!(app.spaces.shown().project, name("web"));
        assert!(app.details.is_none() && app.talk.is_none() && app.closed.is_none());
        assert!(app.menu.is_none() && app.command_for.is_none());
        assert_eq!(app.to_session, [Command::Close], "the session of the agent");
        assert_eq!(
            app.spaces.shown().selected,
            Some(id(2)),
            "the first of Ready"
        );
        app.spaces.shown_mut().select(id(1));

        app.show(&name("api"));

        assert_eq!(
            app.spaces.shown().selected,
            Some(id(2)),
            "the card that was chosen"
        );
        assert!(app.details.is_none());
        app.show(&name("web"));
        assert_eq!(app.spaces.shown().selected, Some(id(1)));
        app.show(&name("nope"));
        assert_eq!(
            app.spaces.shown().project,
            name("web"),
            "an unknown project"
        );
    }

    #[test]
    fn an_update_with_an_unknown_number_changes_nothing() {
        let mut app = two_projects(&[(1, TaskState::Running)], &[(1, TaskState::Passed)]);
        app.open_details();
        let before = (tasks_of(&mut app, API), tasks_of(&mut app, WEB));
        let revision = app.wanted().unwrap().revision;

        let tasks = vec![task(7, TaskState::Queued, "r", 1)];
        app.daemon(
            9,
            Update::Message(Response::Snapshot(Snapshot { seq: 3, tasks })),
        );
        app.daemon(9, Update::Lost("gone".to_owned()));
        app.daemon(9, Update::OtherVersion);
        app.daemon(0, event(1, TaskState::Passed));

        assert_eq!((tasks_of(&mut app, API), tasks_of(&mut app, WEB)), before);
        assert_eq!(app.spaces.shown().link, Link::Live);
        assert_eq!(app.wanted().unwrap().revision, revision);
        assert_eq!(app.bottom, Bottom::Keys);
    }

    #[test]
    fn an_answer_for_a_hidden_project_names_it_and_one_for_the_shown_project_does_not() {
        let mut app = two_projects(&[(1, TaskState::Running)], &[(3, TaskState::Running)]);
        let done = |project: &str| Answer::Done {
            form: 0,
            project: name(project),
            purpose: Purpose::New,
            result: Ok(Box::new(Response::Task(
                task(3, TaskState::Running, "r", 1).task,
            ))),
        };

        app.answered(done("web"));
        assert_eq!(app.bottom, Bottom::done("web: Created task 3 on nook/3."));

        app.answered(done("api"));
        let said = "Created task 3 on nook/3.";
        assert_eq!(app.bottom, Bottom::done(said));

        let refused = Answer::Done {
            form: 0,
            project: name("web"),
            purpose: Purpose::New,
            result: Err("the daemon does not run".to_owned()),
        };
        app.answered(refused);
        let said = "web: No new task: the daemon does not run";
        assert_eq!(app.bottom, Bottom::Wrong(said.to_owned()));
    }

    #[test]
    fn a_conversation_that_started_in_a_hidden_project_is_not_opened_but_told() {
        let mut app = two_projects(&[(1, TaskState::Running)], &[(3, TaskState::Running)]);
        app.spaces
            .by_project_mut(&name("web"))
            .unwrap()
            .starting
            .insert(id(3));

        let started = Answer::Started {
            project: name("web"),
            task: id(3),
            result: Ok(()),
        };
        app.answered(started);

        assert!(app.talk.is_none());
        assert!(
            app.spaces
                .by_project(&name("web"))
                .unwrap()
                .starting
                .is_empty()
        );
        let said = "web: The agent of task 3 waits for you. i opens the conversation.";
        assert_eq!(app.bottom, Bottom::Message(said.to_owned()));
    }

    #[test]
    fn what_a_dialog_asks_names_the_project_that_is_shown() {
        let mut app = two_projects(&[(1, TaskState::Running)], &[(3, TaskState::Running)]);
        app.show(&name("web"));

        press_keys(&mut app, "n");
        press_keys(&mut app, "do it");
        app.event(Key::Key(KeyCode::Enter.into()));

        let asked = app.asks.drain(..).find_map(|ask| match ask {
            Ask::Do {
                project, request, ..
            } => Some((project, request)),
            _ => None,
        });
        let (project, request) = asked.expect("the daemon was asked");
        assert_eq!(project, name("web"));
        assert!(
            matches!(request, nook_core::protocol::Request::Run(run) if run.project == name("web"))
        );
    }
}

#[cfg(test)]
mod pull_request_tests {
    use std::time::Duration;

    use nook_core::activity::Activity;
    use nook_core::protocol::{Response, TaskActivity};
    use nook_core::pull_request::{PullRequestCheckOutcome, PullRequestState, ReviewVerdict};
    use nook_core::subscription::TaskOverview;
    use nook_core::task::{TaskId, TaskState};
    use ratatui::crossterm::event::{Event, KeyCode};

    use super::{App, Board, Group, Update};
    use crate::fixtures::{
        act, app, conflicting, from_daemon, github, in_state, now, observe, put, render, render_at,
        task, text, with_check, with_review, with_status,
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

        let board = app.spaces.shown().board();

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
            reached.push(app.spaces.shown().selected.unwrap().get());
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
        app.spaces.shown_mut().select(TaskId::new(2).unwrap());
        assert_eq!(
            app.spaces
                .shown()
                .board()
                .position(app.spaces.shown().selected.unwrap())
                .unwrap()
                .0,
            Group::NeedsYou
        );

        // The agent answered, and Nook pushed.
        let answered = with_review(github(), "mika", ReviewVerdict::ChangesRequested, true);
        observe(&mut app, 2, answered);

        assert_eq!(app.spaces.shown().selected, TaskId::new(2));
        let board = app.spaces.shown().board();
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

        assert_eq!(app.spaces.shown().selected, TaskId::new(2));
        assert_eq!(ids(&app.spaces.shown().board(), Group::NeedsYou), [2, 1]);
    }

    /// Whether the board shows `needle` `seconds` after [`now`].
    fn shows(app: &mut App, seconds: u64, needle: &str, size: (u16, u16)) -> bool {
        let at = now() + Duration::from_secs(seconds);
        let screen = text(render_at(app, at, size).backend().buffer());
        screen.contains(needle)
    }

    #[test]
    fn a_card_says_that_the_agent_is_quiet_after_a_minute_until_it_prints_again() {
        for size in [(80, 24), (120, 34)] {
            let running = task(1, TaskState::Running, "setup finished", 600);
            let mut app = app(Scheme::Plain, vec![running]);
            assert!(!shows(&mut app, 3600, "quiet", size), "it never printed");

            act(&mut app, 1, 0, false);
            assert!(!shows(&mut app, 59, "quiet", size));
            assert!(shows(&mut app, 60, "the agent works · quiet 1m", size));
            assert!(shows(&mut app, 240, "the agent works · quiet 4m", size));

            app.clock = now() + Duration::from_secs(240);
            let printed = Response::Activity(TaskActivity {
                task: TaskId::new(1).unwrap(),
                activity: Activity {
                    last_output: Some(app.clock),
                    waits_for_user: false,
                },
            });
            from_daemon(&mut app, Update::Message(printed));
            assert!(!shows(&mut app, 240, "quiet", size));
            assert!(shows(&mut app, 240, "the agent works", size));
        }
    }

    #[test]
    fn a_conversation_that_waits_needs_the_user_until_the_agent_goes_on() {
        let mut talk = task(2, TaskState::Running, "talk", 600);
        talk.interactive = true;
        let others = [
            task(1, TaskState::NeedsReview, "a signal", 60),
            task(3, TaskState::Failed, "f", 60),
            talk,
        ];
        let mut app = app(Scheme::Plain, others.to_vec());
        app.spaces.shown_mut().select(TaskId::new(2).unwrap());
        assert_eq!(ids(&app.spaces.shown().board(), Group::Working), [2]);

        act(&mut app, 2, 10, true);

        let board = app.spaces.shown().board();
        assert_eq!(ids(&board, Group::NeedsYou), [2, 1, 3]);
        assert_eq!(ids(&board, Group::Working), Vec::<u64>::new());
        assert_eq!(app.spaces.shown().selected, TaskId::new(2));
        for size in [(80, 24), (120, 34)] {
            assert!(shows(&mut app, 0, "waits for you", size));
            assert!(shows(&mut app, 0, "3 need you", size));
            assert!(shows(&mut app, 0, "1/4 running", size), "it has its slot");
        }

        act(&mut app, 2, 0, false);

        let board = app.spaces.shown().board();
        assert_eq!(ids(&board, Group::NeedsYou), [1, 3]);
        assert_eq!(ids(&board, Group::Working), [2]);
        assert!(!shows(&mut app, 0, "waits for you", (120, 34)));
        assert!(shows(&mut app, 0, "talking with you", (120, 34)));
    }

    #[test]
    fn a_merged_task_leaves_the_board_without_a_key_press() {
        let passed = with_status(2, github(), 60);
        let mut app = app(
            Scheme::Plain,
            vec![task(1, TaskState::Failed, "f", 1), passed.clone()],
        );
        render(&mut app, 120, 34);
        app.spaces.shown_mut().select(TaskId::new(2).unwrap());

        put(
            &mut app,
            TaskOverview {
                task: task(2, TaskState::Merged, "PR #40", 1).task,
                previous_state: Some(TaskState::Passed),
                ..passed
            },
        );

        assert_eq!(
            ids(&app.spaces.shown().board(), Group::Ready),
            Vec::<u64>::new()
        );
        assert_eq!(app.spaces.shown().board().closed, 1);
        // What was chosen moves to the task that is left.
        assert_eq!(app.spaces.shown().selected, TaskId::new(1));
    }
}
