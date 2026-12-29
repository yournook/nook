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
use nook_core::protocol::{LeadMark, Response, TaskActivity};
use nook_core::subscription::LiveTasks;
use nook_core::task::{NotClosed, Task, TaskId, TaskState};
use nook_core::ui_settings::{InUse, KeyAction, Keys, Said, Setting, Window};
use nook_core::usage::Usage;
use ratatui::layout::Position;

use crate::accounts::AccountsDialog;
use crate::agree::AgreeDialog;
use crate::asker::Ask;
use crate::behind::BehindForm;
use crate::card::{Standing, fit_reason, reason, waits_on_pull_request};
use crate::clipboard::Clipboard;
use crate::closed::Closed;
use crate::details::{Details, Told};
use crate::field::Field;
use crate::form::Form;
use crate::help::Topic;
use crate::keys::{label, name};
use crate::last::Last;
use crate::lead_talk::LeadTalk;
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
use crate::talk_to::TalkTo;
use crate::terminal::Keyboard;
use crate::text::fold;
use crate::theme::{Hue, Theme};
use crate::then::with_needed;
use crate::trial;
use crate::ui::Hits;

/// The width from which the board has four columns. Below it, there is one
/// list.
const BOARD_WIDTH: u16 = 100;

/// How long a task of the list is the chosen one until what helps it is read. Somebody who moves
/// on, also with a key that is held, is faster.
const STANDS_STILL: Duration = Duration::from_millis(200);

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
            let waits = overview.state == TaskState::NeedsReview
                || overview.state.is_pending()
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
    /// The question who `i` talks to, which one more key answers.
    TalkTo(TalkTo),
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

#[cfg_attr(test, derive(Clone, Debug))]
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
    /// When the task of that was drawn first as the chosen one.
    glance_since: Option<SystemTime>,
    /// What was just typed to choose a task or a project.
    pub(crate) digits: Option<Digits>,
    /// The list of the closed tasks, if it is open over the board.
    pub(crate) closed: Option<Closed>,
    /// The details that are open over the board, or over that list.
    pub(crate) details: Option<Details>,
    /// The conversation that is open in place of the details of its task, which are
    /// behind it.
    pub(crate) talk: Option<Talk>,
    /// The conversation with a lead that is open over the board or over the list of projects,
    /// never together with [`Self::talk`]. It is boxed, so that the state of the UI stays small.
    pub(crate) lead: Option<Box<LeadTalk>>,
    /// When the lead that the user typed to was gone, or when they typed last to one that is not
    /// there.
    pub(crate) unheard: Option<SystemTime>,
    /// What each lead does that an agent can be, as the daemon told it last.
    pub(crate) leads: Vec<LeadMark>,
    /// What has to be done to the terminal of the agent or the lead, until it is done.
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
    /// The list of what can be done, with what the chosen entry does: others can come before it
    /// while the list is open.
    pub(crate) menu: Option<crate::keys::Press>,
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
    /// What there is to say about the settings, once nothing else is said and nothing waits.
    pub(crate) about_settings: Option<Box<Said>>,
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
    /// The settings of the screen. Those for a part that keeps its own are there too.
    pub(crate) settings: Box<InUse>,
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
    /// Since when the open details say that the settings have to be corrected, after the last
    /// answer about them.
    pub(crate) settings_wrong_since: Option<SystemTime>,
}

impl App {
    pub(crate) fn new(spaces: Spaces, theme: Theme) -> Self {
        Self {
            spaces,
            choosing: None,
            projects: ProjectList::default(),
            glance: None,
            glance_since: None,
            digits: None,
            closed: None,
            details: None,
            talk: None,
            lead: None,
            unheard: None,
            leads: Vec::new(),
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
            about_settings: None,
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
            settings: Box::default(),
            turns_in: None,
            notifier: Notifier::default(),
            selection: None,
            last_press: None,
            clipboard: Clipboard::default(),
            settings_wrong_since: None,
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
            has_hints: self.settings.is_on(Setting::Hints),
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
                // What helps can have to wait for the last two.
                Response::Snapshot { .. }
                | Response::ProjectStop { .. }
                | Response::NoRoom { .. } => true,
                // What helps can wait for a task that this one needs.
                Response::Event(recorded) => with_needed(live, task).contains(&recorded.task),
                // The details say it too, and no event does.
                Response::RulesPutOff { tasks } => {
                    let now = tasks.iter().find(|put_off| put_off.task == task);
                    let known = live.task(task).and_then(|task| task.rule_put_off.as_ref());
                    now.map(|put_off| &put_off.why) != known
                }
                Response::TasksNotClosed { tasks } => {
                    let now = tasks.iter().find(|not_closed| not_closed.task == task);
                    let now = now.cloned().map(NotClosed::from);
                    let known = live.task(task).and_then(|task| task.not_closed.as_ref());
                    now.as_ref() != known
                }
                // That is why it needs the user, and no event says it.
                Response::Activity(now) if now.task == task => { live.task(task) }
                    .is_some_and(|it| it.waits_for_user() != now.activity.waits_for_user),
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
            // The first try to close a merged task can fail without a word, and no event says that
            // a later one failed too.
            Update::Message(Response::TasksNotClosed { .. }) => true,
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
                if space.hears_of_a_retry_stop(&message) {
                    self.notifier.add_retry_stop(number);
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
                Read::History { reading, history } => details.take_history(reading, history),
            }
        }
        self.offer_more_time();
        self.settle_details();
    }

    /// What the reader has to read: for the open details, or else for a dialog or
    /// the box under the board. The list has no box, only the keys for a task that needs the user,
    /// so it waits until the choice stands still.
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
            .filter(|_| {
                let is_shown = self.layout == Layout::Columns || self.form.is_some();
                is_shown || self.list_reads_in() == Some(Duration::ZERO)
            })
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
    pub(crate) fn glanced(&self) -> Option<&Reading> {
        let (of, glance) = self.glance.as_ref()?;
        (*of == self.spaces.shown().number).then_some(glance)
    }

    /// How long it is until the list has the chosen task read, if that needs the user.
    pub(crate) fn list_reads_in(&self) -> Option<Duration> {
        let since = self.glance_since.filter(|_| self.layout == Layout::List)?;
        let overview = self.spaces.shown().live.task(self.glanced()?.task)?;
        // A clock that was set back does not make it wait longer.
        let stood = self.clock.duration_since(since).unwrap_or(STANDS_STILL);
        (!overview.causes().is_empty()).then(|| STANDS_STILL.saturating_sub(stood))
    }

    /// Notes when the chosen task was drawn first.
    pub(crate) fn note_the_choice(&mut self) {
        self.glance_since.get_or_insert(self.clock);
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
            self.glance_since = None;
        }
    }

    /// Has what is known about `task` read again, because nothing tells it when somebody changes
    /// files.
    pub(crate) fn read_again(&mut self, task: TaskId) {
        let number = self.next_number();
        let details = self.details.as_mut().map(|details| &mut details.reading);
        let glance = self.glance.as_mut().map(|(_, glance)| glance);
        for reading in details.into_iter().chain(glance) {
            if reading.task == task {
                reading.read_again(number);
            }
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
            // Nothing that is there already is read again, unless it can have changed: nothing
            // tells it when somebody changes files.
            let read = self.glanced().filter(|glance| glance.task == id);
            let read = read.filter(|glance| matches!(glance.known(), Some(Ok(_))));
            let mut reading = read.cloned().unwrap_or_else(|| Reading::new(id, number));
            let overview = self.spaces.shown().live.task(id);
            if overview.is_some_and(Task::takes_commits) {
                reading.read_again(number);
            }
            self.details = Some(Details::new(reading));
        }
    }

    /// Makes the open details fit what was read and what is chosen.
    pub(crate) fn settle_details(&mut self) {
        self.settle_the_project();
        self.look_at_selected();
        let number = self.next_number();
        if let Some(details) = &mut self.details {
            details.tell(Told {
                names_accounts: Kind::all().any(|kind| self.accounts.has_several(kind)),
                machine: self.machine.clone(),
            });
            let now = Now {
                at: self.clock,
                zone: &self.zone,
            };
            let live = &self.spaces.shown().live;
            if let Some(told) = live.disk() {
                details.take_disk(told.of(details.task));
            }
            let keys = &self.settings.keys().on(Window::Details);
            details.show_conflicts(live, keys);
            details.relate(live, now, keys);
            details.settle(number, keys);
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
        if self.list_has_keys() || self.lead.is_some() {
            // The conversation opens neither over the list of projects nor over one with a lead.
            self.bottom = Bottom::Message(waits_for_you(id, self.settings.keys()));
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
        if self.bottom.asks() {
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
        if self.closed.is_some() {
            if !self.find_closed(&needle, forward) {
                self.bottom = Bottom::Wrong(format!("Nothing in this list has \"{text}\" in it."));
            }
            return;
        }
        let order = self.board().in_list_order();
        let mut order = around(order, self.spaces.selected(), forward).into_iter();
        let found = order.find(|&card| {
            let found = self.spaces.find(card);
            found.is_some_and(|(_, overview)| contains(overview, &needle, self.now()))
        });
        match found {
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
pub(crate) fn waits_for_you(task: TaskId, keys: &Keys) -> String {
    let opens = match label(keys, KeyAction::Talk) {
        key if key.is_empty() => name(keys, KeyAction::Talk),
        key => format!("{key} t"),
    };
    format!("The agent of task {task} waits for you. On the board, {opens} opens the conversation.")
}

/// Whether the number, the prompt, the reason (as it is shown on the card and below the
/// board, and as it was recorded), or the branch of the task has `needle`, which is folded,
/// in it.
pub(crate) fn contains(overview: &Task, needle: &str, now: Now<'_>) -> bool {
    let has = |text: &str| fold(text).contains(needle);
    has(&overview.id.to_string())
        || has(&fit_reason(overview, now, usize::MAX, true))
        || has(&reason(overview, now))
        || has(&overview.reason)
        || has(&overview.branch)
        || overview.prompt.as_deref().is_some_and(has)
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod pull_request_tests;
