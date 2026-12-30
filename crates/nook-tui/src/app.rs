//! The state of the UI. It does no I/O: messages and keys go in, and a drawing
//! reads what it needs.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime};

use nook_client::clock::{Now, TimeZone};
use nook_protocol::account::AccountList;
use nook_protocol::event::Event;
use nook_protocol::protocol::{Response, TaskActivity};
use nook_protocol::task::{NotClosed, Task};
use nook_protocol::usage::Usage;

use crate::accounts::AccountsDialog;
use crate::agree::AgreeDialog;
use crate::asker::Ask;
use crate::card::{fit_reason, reason};
use crate::clipboard::Clipboard;
use crate::closed::Closed;
use crate::details::Details;
use crate::field::Field;
use crate::form::Form;
use crate::help::Topic;
use crate::last::Last;
use crate::lead_talk::LeadTalk;
use crate::machine::Machine;
use crate::motion::Motion;
use crate::new_project::NewProject;
use crate::notify::Notifier;
use crate::parts::Look;
use crate::project_form::ProjectForm;
use crate::project_group::{Card, Digits, Entry};
use crate::projects::ProjectList;
use crate::reader::Reading;
use crate::second_key::FirstKey;
use crate::select::{Press, Selection};
use crate::session::Command;
use crate::sign_in::SignIn;
use crate::space::{Spaces, ToFollow};
use crate::talk::Talk;
use crate::terminal::Keyboard;
use crate::text::fold;
use crate::theme::Theme;
use crate::then::with_needed;
use crate::trial;
use crate::ui::Hits;
use crate::ui_settings::{InUse, Said, Setting};

use ratatui::layout::Position;

pub(crate) mod choice;
mod reading;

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
    /// The first of two keys, or the question who `talk` is for, until one more key.
    Waits(FirstKey),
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
    /// The results of the selected task, which say what the board offers for it. They
    /// are read for this one task, so nothing has to be sent for all the others. Before them
    /// is the number of the space of its project.
    glance: Option<(u64, Reading)>,
    /// When the task of that was drawn first as the chosen one.
    glance_since: Option<SystemTime>,
    /// What was just typed to choose a task or a project.
    pub(crate) digits: Option<Digits>,
    /// The list of the closed tasks, if it is open in place of the board.
    pub(crate) closed: Option<Closed>,
    /// The details that are open in place of the board or of that list.
    pub(crate) details: Option<Details>,
    /// The conversation that is open in place of the details of its task, which are
    /// behind it.
    pub(crate) talk: Option<Talk>,
    /// The conversation with a lead that is open in place of the board,
    /// never together with [`Self::talk`]. It is boxed, so that the state of the UI stays small.
    pub(crate) lead: Option<Box<LeadTalk>>,
    /// When the lead that the user typed to was gone, or when they typed last to one that is not
    /// there.
    pub(crate) unheard: Option<SystemTime>,
    /// What has to be done to the terminal of the agent or the lead, until it is done.
    pub(crate) to_session: Vec<Command>,
    /// The dialog that asks before something is done, over everything else.
    pub(crate) form: Option<Form>,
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
            to_session: Vec::new(),
            form: None,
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

    /// Whether the board is on the screen, and no task, conversation, or list in place of it.
    pub(crate) fn shows_the_board(&self) -> bool {
        self.details.is_none() && self.closed.is_none() && self.lead.is_none()
    }

    /// Whether a dialog, the list of keys, the usage, or the help is over the screen.
    /// They take the keys, and what is behind them cannot be clicked.
    pub(crate) fn is_covered(&self) -> bool {
        self.has_dialog()
            || self.menu.is_some()
            || self.help.is_some()
            || self.shows_usage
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

    /// How things are drawn that nothing covers.
    pub(crate) fn look_on_top(&self) -> Look {
        Look {
            theme: self.theme,
            pointer: self.pointer,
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

    pub(crate) fn next_number(&mut self) -> u64 {
        self.last_number += 1;
        self.last_number
    }
}

/// Whether the number, the issue, the prompt, the reason (as it is shown on the card and below the
/// board, and as it was recorded), or the branch of the task has `needle`, which is folded,
/// in it.
fn contains(overview: &Task, needle: &str, now: Now<'_>) -> bool {
    let has = |text: &str| fold(text).contains(needle);
    has(&overview.id.to_string())
        || { overview.issue.as_ref() }.is_some_and(|issue| has(&format!("#{}", issue.number)))
        || has(&fit_reason(overview, now, usize::MAX))
        || has(&reason(overview, now))
        || has(&overview.reason)
        || has(&overview.branch)
        || overview.prompt.as_deref().is_some_and(has)
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod pull_request_tests;
