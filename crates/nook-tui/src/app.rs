//! The state of the UI. It does no I/O: messages and keys go in, and a drawing
//! reads what it needs.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime};

use nook_client::clock::{Now, TimeZone};
use nook_core::account::AccountList;
use nook_core::config::Kind;
use nook_core::event::Event;
use nook_core::project::ProjectName;
use nook_core::protocol::{Response, TaskActivity};
use nook_core::subscription::LiveTasks;
use nook_core::task::{Task, TaskId, TaskState};
use nook_core::usage::Usage;
use ratatui::layout::Position;

use crate::accounts::AccountsDialog;
use crate::agree::AgreeDialog;
use crate::asker::Ask;
use crate::behind::BehindForm;
use crate::card::{Standing, fit_reason, reason, waits_on_pull_request};
use crate::clipboard::Clipboard;
use crate::closed::Closed;
use crate::details::Details;
use crate::field::Field;
use crate::form::Form;
use crate::help::Topic;
use crate::last::Last;
use crate::machine::Machine;
use crate::motion::Motion;
use crate::new_project::NewProject;
use crate::notify::Notifier;
use crate::number::NumberDialog;
use crate::parts::Look;
use crate::project_form::ProjectForm;
use crate::project_group::{Card, Digits, Entry};
use crate::projects::ProjectList;
use crate::reader::{Read, Reading, Results, Wanted};
use crate::select::{Press, Selection};
use crate::session::Command;
use crate::sign_in::SignIn;
use crate::space::{Spaces, ToFollow};
use crate::talk::Talk;
use crate::terminal::Keyboard;
use crate::text::fold;
use crate::theme::{Hue, Theme};
use crate::trial;
use crate::ui::Hits;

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
    /// The daemon answered that it does not follow the project, for this reason. The tasks may
    /// be out of date.
    Refused(String),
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
#[derive(Debug)]
pub(crate) struct Board<K = TaskId> {
    columns: [Vec<K>; 4],
    /// How many tasks are closed, so that they are not on the board.
    pub(crate) closed: usize,
    /// How many tasks have a slot. A conversation has none.
    pub(crate) running: usize,
}

impl Board {
    pub(crate) fn new(live: &LiveTasks) -> Self {
        Self::of(live.tasks().map(|overview| (0, overview.id, overview)))
    }
}

impl<K: Copy + PartialEq> Board<K> {
    /// The board with `tasks`: the place of the project of each among those of the board,
    /// what the task is known by, and the task.
    pub(crate) fn of<'a>(tasks: impl Iterator<Item = (usize, K, &'a Task)>) -> Self {
        let mut columns: [Vec<(usize, K, &Task)>; 4] = Default::default();
        let (mut closed, mut running) = (0, 0);
        for entry in tasks {
            match Standing::of(entry.2).group {
                Some(group) => columns[group.column()].push(entry),
                None => closed += 1,
            }
            if entry.2.takes_slot() {
                running += 1;
            }
        }
        // Those that have not started are in the order in which they will, and the ones of
        // which nobody knows that are last.
        columns[Group::Queued.column()].sort_by_key(|(project, _, overview)| {
            let place = overview.turn.as_ref().and_then(|turn| turn.place);
            (place.is_none(), place, *project, overview.id)
        });
        // Every other group shows the newest of each project first.
        for group in [Group::Working, Group::Ready] {
            columns[group.column()]
                .sort_by_key(|(project, _, overview)| (*project, std::cmp::Reverse(overview.id)));
        }
        // What only waits for a decision or an answer comes first, a pull request that
        // needs the user among it, then what failed a gate, and then what went wrong.
        columns[Group::NeedsYou.column()].sort_by_key(|(project, _, overview)| {
            let waits = matches!(overview.state, TaskState::NeedsReview | TaskState::Waiting)
                || overview.waits_for_user()
                || waits_on_pull_request(overview);
            (
                !waits,
                overview.state == TaskState::Error,
                *project,
                std::cmp::Reverse(overview.id),
            )
        });
        Self {
            columns: columns.map(|column| column.into_iter().map(|(_, key, _)| key).collect()),
            closed,
            running,
        }
    }

    pub(crate) fn column(&self, group: Group) -> &[K] {
        &self.columns[group.column()]
    }

    /// The tasks in the order of the list.
    pub(crate) fn in_list_order(&self) -> Vec<K> {
        Group::LIST
            .into_iter()
            .flat_map(|group| self.column(group).iter().copied())
            .collect()
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.columns.iter().all(Vec::is_empty)
    }

    /// The group of a task and its place in the group.
    pub(crate) fn position(&self, id: K) -> Option<(Group, usize)> {
        Group::COLUMNS.into_iter().find_map(|group| {
            self.column(group)
                .iter()
                .position(|&other| other == id)
                .map(|index| (group, index))
        })
    }

    /// The task that a person sees first: the first that needs them, else the
    /// first of the list.
    pub(crate) fn first(&self) -> Option<K> {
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

#[derive(Debug)]
pub(crate) struct App {
    /// The projects, and which one has its board shown. What is below belongs to the
    /// shown one, or is not about a project.
    pub(crate) spaces: Spaces,
    /// What was shown before the list of projects got the keys. The list has them while
    /// this is set.
    pub(crate) choosing: Option<Entry>,
    /// How the list of projects is placed.
    pub(crate) projects: ProjectList,
    /// The results of the selected task, which the box under the board shows. They are
    /// read for this one task, so nothing has to be sent for all the others. Before them is
    /// the number of the space of its project.
    glance: Option<(u64, Reading)>,
    /// What was just typed to choose a task or a project.
    pub(crate) digits: Option<Digits>,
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
    /// The dialog about the tasks behind a dropped or cleaned one, never together with another.
    pub(crate) behind: Option<Box<BehindForm>>,
    /// The dialog that adds, renames, or removes a project. It is never open
    /// together with [`Self::form`]. It is boxed, so that the state of the UI stays
    /// small.
    pub(crate) project_form: Option<Box<ProjectForm>>,
    /// The dialog about the `nook.toml` of a project that is added, which takes the place of
    /// [`Self::project_form`].
    pub(crate) new_project: Option<Box<NewProject>>,
    /// What has to be done to the trial of the gates, until it is done.
    pub(crate) to_trial: Vec<trial::Command>,
    /// The home directory, which the dialogs show as `~` and where they look for
    /// repositories.
    pub(crate) home: Option<PathBuf>,
    /// Where the daemon is, and so everything that the screen shows.
    pub(crate) machine: Machine,
    /// The folder of the repository in which the user started the UI, if it was not
    /// registered then. The dialog that adds a project offers it first.
    pub(crate) started_in: Option<PathBuf>,
    /// What [`Self::newly_open`] gave last.
    pub(crate) told_open: Option<Last>,
    /// What each dialog about projects whose answer has not come was about, as the user knows
    /// it. It can be gone from the list before the answer.
    pub(crate) asked_about: BTreeMap<u64, String>,
    /// The spaces that have no thread yet that follows their projects, until the
    /// loop starts them.
    pub(crate) to_follow: Vec<ToFollow>,
    /// The list of what can be done, with the place of the chosen entry.
    pub(crate) menu: Option<usize>,
    /// The topic that the help shows, if it is open. It is over everything else, and
    /// what is behind it stays as it is.
    pub(crate) help: Option<Topic>,
    /// What the daemon knows of the usage of each kind of agent, or `None` without a
    /// connection to it.
    pub(crate) usage: Option<Vec<Usage>>,
    /// The accounts, as the daemon told them last.
    pub(crate) accounts: AccountList,
    /// Whether the dialog with the usage and the accounts is open, over everything else.
    pub(crate) shows_usage: bool,
    /// What that dialog keeps while it is open.
    pub(crate) account_dialog: AccountsDialog,
    /// The sign-in to a new account, over that dialog. It is boxed, so that the state of the UI
    /// stays small.
    pub(crate) sign_in: Option<Box<SignIn>>,
    /// What has to be done to its terminal, until it is done.
    pub(crate) to_sign_in: Vec<Command>,
    /// The dialog about a pull request or an issue, over everything else. It is boxed, so
    /// that the state of the UI stays small.
    pub(crate) number: Option<Box<NumberDialog>>,
    /// The dialog with the issues that wait for a person, over the board.
    pub(crate) agree: Option<Box<AgreeDialog>>,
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
    pub(crate) command_for: Option<Card>,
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
    /// For how long the daemon has not answered, once that is worth a notice.
    pub(crate) waits: Option<Duration>,
}

impl App {
    pub(crate) fn new(spaces: Spaces, theme: Theme) -> Self {
        Self {
            spaces,
            choosing: None,
            projects: ProjectList::default(),
            glance: None,
            digits: None,
            closed: None,
            details: None,
            talk: None,
            to_session: Vec::new(),
            form: None,
            behind: None,
            project_form: None,
            new_project: None,
            to_trial: Vec::new(),
            waits: None,
            home: None,
            machine: Machine::default(),
            started_in: None,
            told_open: None,
            asked_about: BTreeMap::new(),
            to_follow: Vec::new(),
            menu: None,
            help: None,
            usage: None,
            accounts: AccountList::default(),
            shows_usage: false,
            account_dialog: AccountsDialog::default(),
            sign_in: None,
            to_sign_in: Vec::new(),
            number: None,
            agree: None,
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

    /// Whether the open dialog has something that the user wrote.
    #[cfg(test)]
    pub(crate) fn has_dialog_text(&self) -> bool {
        let task = self.form.as_ref().is_some_and(crate::form::Form::has_text);
        task || self
            .project_form
            .as_ref()
            .is_some_and(|form| form.has_text())
    }

    /// Whether a dialog, the list of keys, the usage, or the help is over the screen.
    /// They take the keys, and what is behind them cannot be clicked.
    pub(crate) fn is_covered(&self) -> bool {
        self.has_dialog()
            || self.menu.is_some()
            || self.help.is_some()
            || self.shows_usage
            || self.number.is_some()
            || self.agree.is_some()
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

    /// When and where the user reads the screen.
    pub(crate) fn now(&self) -> Now<'_> {
        Now {
            at: self.clock,
            zone: &self.zone,
        }
    }

    /// What to send to the terminal now, see [`Notifier::due`].
    pub(crate) fn due(&mut self, now: Instant) -> Option<Vec<u8>> {
        let clock = Now {
            at: self.clock,
            zone: &self.zone,
        };
        self.notifier.due(&self.spaces, now, clock)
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
        let mut on_the_board = self.spaces.on_the_board().into_iter();
        let is_on_the_board = on_the_board.any(|space| space.number == number);
        if let Update::Message(message) = &update
            && is_shown
            && !matches!(message, Response::Error { .. })
        {
            let number = self.next_number();
            let live = &self.spaces.shown().live;
            let is_about = |task| match message {
                Response::Snapshot { .. } => true,
                Response::Event(recorded) => recorded.task == task,
                // The details say it too, and no event does.
                Response::RulesPutOff { tasks } => {
                    let now = tasks.iter().find(|put_off| put_off.task == task);
                    let known = live.task(task).and_then(|task| task.rule_put_off.as_ref());
                    now.map(|put_off| &put_off.why) != known
                }
                _ => false,
            };
            if let Some(details) = &mut self.details
                && is_about(details.task)
            {
                details.reading.outdated(number);
            }
            if let Some((_, glance)) = &mut self.glance
                && is_about(glance.task)
            {
                glance.outdated(number);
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
        let was_lost = matches!(space.link, Link::Lost(_));
        match update {
            Update::Message(Response::Error { message, .. }) => {
                space.link = Link::Refused(message);
            }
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
            match space.link {
                Link::Live if was_lost => self.say_it_is_back(),
                Link::Lost(_) => self.say_it_is_not_back(),
                _ => {}
            }
        }
        if is_on_the_board {
            self.sync();
        } else if let Some(space) = self.spaces.by_number_mut(number) {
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
            && let Some((_, glance)) = &mut self.glance
            && glance.task == *task
        {
            glance.take(*revision, results.clone());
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
                Read::Counted(new) if new.project == *shown && new.task == details.task => {
                    details.take_count(new.run, new.count);
                }
                Read::Results { .. } | Read::Counted(_) => {}
                Read::Text { reading, text } => details.take_text(reading, text),
            }
        }
        self.offer_more_time();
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
                (wanted.source, wanted.grows, wanted.counts) = (None, false, None);
            }
            return Some(wanted);
        }
        self.glanced()
            .filter(|_| self.layout == Layout::Columns || self.form.is_some())
            .map(|glance| Wanted {
                project: project.clone(),
                task: glance.task,
                revision: glance.revision,
                reading: 0,
                source: None,
                grows: false,
                counts: None,
            })
    }

    /// What is read at a glance, if it is of the project that what the user does is for: a
    /// task of another one can have the same number.
    fn glanced(&self) -> Option<&Reading> {
        let (of, glance) = self.glance.as_ref()?;
        (*of == self.spaces.shown().number).then_some(glance)
    }

    /// The results of the selected task, once they were read.
    pub(crate) fn glance(&self) -> Option<&Results> {
        self.glanced()
            .filter(|glance| self.spaces.shown().selected == Some(glance.task))
            .and_then(|glance| glance.results.as_ref())
    }

    /// What is read of `task`, for the open details or at a glance.
    pub(crate) fn reading_of(&self, task: TaskId) -> Option<&Reading> {
        let details = self.details.as_ref().map(|details| &details.reading);
        let mut all = details.into_iter().chain(self.glanced());
        all.find(|reading| reading.task == task)
    }

    /// Makes the glance that of the task that a dialog is about, or else that of
    /// the selected one.
    fn look_at_selected(&mut self) {
        let selected = self.spaces.shown().selected;
        let about = self.form.as_ref().and_then(Form::task).or(selected);
        if self.glanced().map(|glance| glance.task) != about {
            let revision = self.next_number();
            let space = self.spaces.shown().number;
            self.glance = about.map(|task| (space, Reading::new(task, revision)));
        }
    }

    pub(crate) fn next_number(&mut self) -> u64 {
        self.last_number += 1;
        self.last_number
    }

    /// Opens the details of the chosen task, unless they are open.
    pub(crate) fn open_details(&mut self) {
        if let Some(id) = self.chosen() {
            self.open_details_of(id);
        }
    }

    /// Opens the details of task `id` of the project that what the user does is for, unless
    /// they are open. Another task can be the chosen one.
    pub(crate) fn open_details_of(&mut self, id: TaskId) {
        if self.details.as_ref().is_none_or(|open| open.task != id) {
            let number = self.next_number();
            // Nothing that is there already is read again.
            let read = self.glanced().filter(|glance| glance.task == id);
            let read = read.filter(|glance| matches!(glance.known(), Some(Ok(_))));
            let read = read.cloned();
            let reading = read.unwrap_or_else(|| Reading::new(id, number));
            self.details = Some(Details::new(reading));
        }
    }

    /// Makes the open details fit what was read and what is chosen.
    pub(crate) fn settle_details(&mut self) {
        self.settle_the_project();
        self.look_at_selected();
        let number = self.next_number();
        if let Some(details) = &mut self.details {
            details.name_accounts(Kind::all().any(|kind| self.accounts.has_several(kind)));
            let now = Now {
                at: self.clock,
                zone: &self.zone,
            };
            details.relate(&self.spaces.shown().live, now);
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
        self.keep_a_closed_selection();
        if self.spaces.shown_group().is_none()
            && let Some(id) = self.spaces.shown_mut().sync()
        {
            self.open_followed(id);
        }
        self.settle_details();
    }

    /// Opens the conversation of a task that the user has just made.
    pub(crate) fn open_followed(&mut self, id: TaskId) {
        if self.list_has_keys() {
            // The conversation does not open over the list of projects.
            self.bottom = Bottom::Message(waits_for_you(id));
        } else {
            self.open_talk(id);
        }
    }

    /// Shows the board of `project`, as [`Self::show_entry`] does.
    pub(crate) fn show(&mut self, project: &ProjectName) {
        self.show_entry(&Entry::Project(project.clone()));
    }

    /// Shows the board of `entry`. What is open over the board that was shown is
    /// closed, and the glance is made again. What is chosen and how far the board is
    /// scrolled stay with each project and each group.
    pub(crate) fn show_entry(&mut self, entry: &Entry) {
        if self.spaces.shown_entry() == *entry || !self.spaces.has(entry) {
            return;
        }
        self.leave_the_board();
        self.spaces.show_entry(entry);
        if matches!(self.spaces.shown().link, Link::Lost(_)) {
            // That was about the project that is left.
            self.say_it_is_not_back();
        }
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
        self.behind = None;
        self.number = None;
        self.agree = None;
        self.glance = None;
    }

    /// Selects the task `steps` places on in the column of the selected one,
    /// or in the list. It stops at the ends.
    pub(crate) fn step(&mut self, steps: isize) {
        let (board, selected) = (self.board(), self.spaces.selected());
        let Some((group, _)) = selected.and_then(|card| board.position(card)) else {
            self.sync();
            return;
        };
        let order = match self.layout {
            Layout::Columns => board.column(group).to_vec(),
            Layout::List => board.in_list_order(),
        };
        if let Some(index) = selected.and_then(|card| order.iter().position(|&o| o == card)) {
            let last = order.len() - 1;
            let target = index.saturating_add_signed(steps).min(last);
            self.choose(order[target]);
        }
    }

    /// Selects a task in the next column to the left or the right that is not
    /// empty, at the same place or the last one there. The list has no columns.
    /// Returns whether there was such a column.
    pub(crate) fn sideways(&mut self, to_the_right: bool) -> bool {
        if self.layout == Layout::List {
            return false;
        }
        let (board, selected) = (self.board(), self.spaces.selected());
        let Some((group, index)) = selected.and_then(|card| board.position(card)) else {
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
        self.choose(column[index.min(column.len() - 1)]);
        true
    }

    /// Selects the next task that needs the user, after the selected one,
    /// going round. If none here does, the first of the next project that has one
    /// is chosen. Says so if there is none anywhere.
    pub(crate) fn next_that_needs_you(&mut self, forward: bool) {
        let needs = self.board().column(Group::NeedsYou).to_vec();
        if let Some(&next) = around(needs, self.spaces.selected(), forward).first() {
            self.choose(next);
        } else if !self.go_to_a_project_that_needs_you(forward) {
            self.bottom = Bottom::done("No task needs you.");
        }
    }

    /// Selects the next task of the board, or of the list of the closed ones if that
    /// is open, that has `text` in its number, its prompt, its reason, or its branch,
    /// after the selected one and going round. Says so if there is none. Forms of a
    /// text that [`fold`] makes the same match.
    pub(crate) fn find(&mut self, text: &str, forward: bool) {
        let needle = fold(text);
        let (order, from) = match &self.closed {
            Some(closed) => {
                let tasks = self.spaces.closed().into_iter();
                (tasks.map(|(card, _)| card).collect(), closed.selected)
            }
            None => (self.board().in_list_order(), self.spaces.selected()),
        };
        let found = around(order, from, forward).into_iter().find(|&card| {
            let found = self.spaces.find(card);
            found.is_some_and(|(_, overview)| contains(overview, &needle, self.now()))
        });
        match found {
            Some(card) if self.closed.is_some() => self.select_closed(card),
            Some(card) => self.choose(card),
            None => {
                self.bottom = Bottom::Wrong(format!("No task has \"{text}\" in it."));
            }
        }
    }
}

/// `all` in the order in which one comes to them after `from`, or before it if `forward` is
/// false, going round. `from` itself is the last one.
pub(crate) fn around<T: PartialEq>(mut all: Vec<T>, from: Option<T>, forward: bool) -> Vec<T> {
    if !forward {
        all.reverse();
    }
    let from = from.and_then(|from| all.iter().position(|it| *it == from));
    all.rotate_left(from.map_or(0, |at| at + 1));
    all
}

/// What is said about a conversation that was not opened.
pub(crate) fn waits_for_you(task: TaskId) -> String {
    format!("The agent of task {task} waits for you. i opens the conversation.")
}

/// Whether the number, the prompt, the reason (as it is shown on the card and below the
/// board, and as it was recorded), or the branch of the task has `needle`, which is folded,
/// in it.
fn contains(overview: &Task, needle: &str, now: Now<'_>) -> bool {
    let has = |text: &str| fold(text).contains(needle);
    has(&overview.id.to_string())
        || has(&fit_reason(overview, now, usize::MAX, true))
        || has(&reason(overview, now))
        || has(&overview.reason)
        || has(&overview.branch)
        || overview.prompt.as_deref().is_some_and(has)
}

#[cfg(test)]
mod tests {
    use crate::fixtures::answers::Asked;

    use std::time::UNIX_EPOCH;

    use nook_core::activity::Activity;
    use nook_core::event::{Event, RecordedEvent, StateChanged};
    use nook_core::protocol::{Response, Snapshot, TaskActivity};
    use nook_core::task::TaskState;
    use ratatui::crossterm::event::{Event as Key, KeyCode};

    use super::{App, Bottom, Link, Update};

    use crate::fixtures::*;
    use crate::form::Purpose;
    use crate::reader::Read;
    use crate::session::Command;
    use crate::theme::{Depth, Scheme, Theme};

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
        tasks.map(|it| (it.id.get(), it.state)).collect()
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
                resumes: false,
                or_anew: false,
                conversation_gone: false,
                agent_in_doubt: false,
                back_from: None,
                more_time: Vec::new(),
                usage_limit: None,
                unused: None,
                failure: None,
                auto_retry: false,
                rule: None,
                limit_step: None,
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
        hidden.follow = Some((id(3), true));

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
        assert_eq!(hidden.follow, None);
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
        assert!(app.details.as_ref().unwrap().reading.known().is_some());
        let revision = app.wanted().unwrap().revision;

        app.daemon(WEB, event(1, TaskState::Passed));

        assert!(
            app.details.as_ref().unwrap().reading.known().is_some(),
            "the results are still up to date"
        );
        assert_eq!(app.wanted().unwrap().revision, revision);

        app.daemon(API, event(1, TaskState::Passed));

        assert!(app.details.as_ref().unwrap().reading.known().is_none());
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
                    last_operation: None,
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
        assert!(app.details.as_ref().unwrap().reading.known().is_none());

        let from_api = Read::Results {
            project: name("api"),
            task: id(1),
            revision,
            results: Ok(Box::new(results)),
        };
        app.read(from_api);
        assert!(app.details.as_ref().unwrap().reading.known().is_some());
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
        app.command_for = app.current_card();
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
        let done = |project: &str| {
            answers::done(
                0,
                name(project),
                Purpose::New,
                Ok(Box::new(Response::Task(
                    task(3, TaskState::Running, "r", 1).into(),
                ))),
            )
        };

        app.answered(done("web"));
        assert_eq!(app.bottom, Bottom::done("web: Created task 3 on nook/3."));

        app.answered(done("api"));
        let said = "Created task 3 on nook/3.";
        assert_eq!(app.bottom, Bottom::done(said));

        let refused = answers::done(
            0,
            name("web"),
            Purpose::New,
            Err("the daemon does not run".to_owned()),
        );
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

        let started = answers::started(name("web"), id(3), Ok(()));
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

        let asked = app
            .asks
            .drain(..)
            .map(answers::asked)
            .find_map(|ask| match ask {
                (_, Asked::Do(project, _, request)) => Some((project, request)),
                _ => None,
            });
        let (project, request) = asked.expect("the daemon was asked");
        assert_eq!(project, name("web"));
        assert!(
            matches!(*request, nook_core::protocol::Request::Run(run) if run.project == name("web"))
        );
    }
}

#[cfg(test)]
mod pull_request_tests {
    use std::time::Duration;

    use nook_core::activity::Activity;
    use nook_core::protocol::{Response, TaskActivity};
    use nook_core::pull_request::{PullRequestCheckOutcome, PullRequestState, ReviewVerdict};
    use nook_core::task::{Task, TaskId, TaskState};
    use ratatui::crossterm::event::{Event, KeyCode};

    use super::{App, Board, Group, Update};
    use crate::fixtures::*;
    use crate::theme::Scheme;

    fn ids(board: &Board, group: Group) -> Vec<u64> {
        board.column(group).iter().map(|id| id.get()).collect()
    }

    fn mixed() -> Vec<Task> {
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
            Task {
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
                    last_operation: None,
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
            Task {
                state: TaskState::Merged,
                reason: "PR #40".to_owned(),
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
