//! The state of the UI. It does no I/O.

use std::collections::BTreeMap;
use std::time::{Duration, Instant, SystemTime};

use nook_client::clock::{Now, TimeZone};
use nook_protocol::event::Event;
use nook_protocol::protocol::{Response, TaskActivity};
use nook_protocol::task::{NotClosed, Task};
use nook_words::Language;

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
use crate::machine::{MachineId, Machines};
use crate::motion::Motion;
use crate::new_project::NewProject;
use crate::new_version::NewVersion;
use crate::notify::Notifier;
use crate::parts::Look;
use crate::project_form::ProjectForm;
use crate::project_group::{Card, Digits, Entry};
use crate::projects::ProjectList;
use crate::reader::Reading;
use crate::second_key::FirstKey;
use crate::select::{Press, Selection};
use crate::session::Command;
use crate::settings_window::SettingsWindow;
use crate::sign_in::SignIn;
use crate::space::Spaces;
use crate::talk::Talk;
use crate::terminal::Keyboard;
use crate::text::fold;
use crate::theme::Theme;
use crate::then::with_needed;
use crate::ui::Hits;
use nook_client::ui_settings::{InUse, Interface, Said, Setting};

use ratatui::layout::Position;

pub(crate) mod choice;
mod reading;

/// Below this width, the board is one list instead of four columns.
const BOARD_WIDTH: u16 = 100;

/// How long a task of the list is the chosen one until what helps it is read. Somebody who moves on
/// with a held key is faster.
const STANDS_STILL: Duration = Duration::from_millis(200);

#[derive(Debug)]
pub(crate) enum Update {
    Message(Response),
    Lost(String),
    /// It belongs to another version of nook, and will not be tried again.
    OtherVersion,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Link {
    Connecting,
    Live,
    Lost(String),
    /// The daemon does not follow the project, for this reason. The tasks may be out of date.
    Refused(String),
    OtherVersion,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LeaveKey {
    Q,
    CtrlC,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Bottom {
    Keys,
    /// Stays until the next key.
    Message(String),
    /// Stays until the next key or until its time is over. It was first drawn at `since`.
    Done {
        text: String,
        since: Option<SystemTime>,
    },
    Wrong(String),
    /// The same key answers the question.
    Leave(LeaveKey),
    Find(Field),
    Command(Field),
    /// The first of two keys, or the question who `talk` is for, until one more key.
    Waits(FirstKey),
}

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
    /// What is below belongs to the shown project, or is not about a project.
    pub(crate) spaces: Spaces,
    /// What was shown before the list of projects got the keys, which it has while this is set.
    pub(crate) choosing: Option<Entry>,
    pub(crate) projects: ProjectList,
    /// The results of the selected task, read for this one only so that nothing has to be sent for
    /// all the others. Before them is the number of the space of its project.
    glance: Option<(u64, Reading)>,
    /// When its task was first drawn as the chosen one.
    glance_since: Option<SystemTime>,
    pub(crate) digits: Option<Digits>,
    pub(crate) closed: Option<Closed>,
    pub(crate) details: Option<Details>,
    /// The person wants all details also of a task that waits, and not its [review](crate::review).
    pub(crate) shows_all: bool,
    /// Is open in place of the details of its task, which are behind it.
    pub(crate) talk: Option<Talk>,
    /// Never together with [`Self::talk`]. It is boxed, so that the state of the UI stays small.
    pub(crate) lead: Option<Box<LeadTalk>>,
    /// When the agent or the lead that the user typed to was gone, or when they typed last to one
    /// that is not there.
    pub(crate) unheard: Option<SystemTime>,
    pub(crate) to_session: Vec<Command>,
    pub(crate) form: Option<Form>,
    /// Never open together with [`Self::form`].
    pub(crate) project_form: Option<Box<ProjectForm>>,
    /// Takes the place of [`Self::project_form`].
    pub(crate) new_project: Option<Box<NewProject>>,
    pub(crate) machines: Machines,
    /// What [`Self::newly_open`] gave last.
    pub(crate) told_open: Option<(MachineId, Last)>,
    /// What each dialog about projects whose answer has not come was about: that can be gone from
    /// the list before the answer.
    pub(crate) asked_about: BTreeMap<u64, String>,
    /// Has what the chosen entry does, because others can come before it while the list is open.
    pub(crate) menu: Option<crate::keys::Press>,
    pub(crate) help: Option<Topic>,
    /// Stays the same if the project that is shown behind it goes away.
    pub(crate) shows_usage: Option<MachineId>,
    pub(crate) account_dialog: AccountsDialog,
    pub(crate) sign_in: Option<Box<SignIn>>,
    pub(crate) to_sign_in: Vec<Command>,
    pub(crate) agree: Option<Box<AgreeDialog>>,
    pub(crate) new_version: Box<NewVersion>,
    pub(crate) settings_window: Box<SettingsWindow>,
    pub(crate) zone: TimeZone,
    pub(crate) asks: Vec<Ask>,
    last_number: u64,
    pub(crate) bottom: Bottom,
    /// What [`Self::bottom`] shows once no field is open there.
    pub(crate) later: Option<Bottom>,
    /// Shown once nothing else is said and nothing waits.
    pub(crate) about_settings: Option<Box<Said>>,
    pub(crate) command_for: Option<Card>,
    pub(crate) search: Option<String>,
    pub(crate) layout: Layout,
    pub(crate) hits: Hits,
    pub(crate) leave: bool,
    pub(crate) theme: Theme,
    pub(crate) keyboard: Keyboard,
    pub(crate) pointer: Option<Position>,
    pub(crate) clock: SystemTime,
    pub(crate) has_motion: bool,
    /// Chooses the language for the whole program. Without it, as in tests, all stays English.
    pub(crate) speaks: fn(Language),
    /// Also has those for a part that keeps its own.
    pub(crate) settings: Box<InUse>,
    /// How long after the last drawing a mark on the screen turns.
    pub(crate) turns_in: Option<Duration>,
    pub(crate) notifier: Notifier,
    pub(crate) selection: Option<Selection>,
    pub(crate) last_press: Option<Press>,
    pub(crate) clipboard: Clipboard,
    /// Since when the open details say that the settings have to be corrected, after the last
    /// answer about them.
    pub(crate) settings_wrong_since: Option<SystemTime>,
}

impl App {
    pub(crate) fn new(spaces: Spaces, machines: Machines, theme: Theme) -> Self {
        Self {
            spaces,
            choosing: None,
            projects: ProjectList::default(),
            glance: None,
            glance_since: None,
            digits: None,
            closed: None,
            details: None,
            shows_all: false,
            talk: None,
            lead: None,
            unheard: None,
            to_session: Vec::new(),
            form: None,
            project_form: None,
            new_project: None,
            machines,
            told_open: None,
            asked_about: BTreeMap::new(),
            menu: None,
            help: None,
            shows_usage: None,
            account_dialog: AccountsDialog::default(),
            sign_in: None,
            to_sign_in: Vec::new(),
            agree: None,
            new_version: Box::new(NewVersion::new(true)),
            settings_window: Box::default(),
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
            speaks: |_| {},
            settings: Box::new(InUse::new(Interface::Terminal)),
            turns_in: None,
            notifier: Notifier::default(),
            selection: None,
            last_press: None,
            clipboard: Clipboard::default(),
            settings_wrong_since: None,
        }
    }

    #[cfg(test)]
    pub(crate) fn has_dialog_text(&self) -> bool {
        let task = self.form.as_ref().is_some_and(crate::form::Form::has_text);
        task || self
            .project_form
            .as_ref()
            .is_some_and(|form| form.has_text())
    }

    /// What covers the screen takes the keys, and what is behind it cannot be clicked.
    pub(crate) fn is_covered(&self) -> bool {
        self.has_dialog()
            || self.menu.is_some()
            || self.help.is_some()
            || self.shows_usage.is_some()
            || self.agree.is_some()
            || self.new_version.dialog.is_open()
            || self.settings_window.open.is_some()
    }

    pub(crate) fn look(&self) -> Look {
        Look {
            pointer: self.pointer.filter(|_| !self.is_covered()),
            ..self.look_on_top()
        }
    }

    pub(crate) fn look_on_top(&self) -> Look {
        Look {
            theme: self.theme,
            pointer: self.pointer,
            motion: self.motion(),
            has_hints: self.settings.is_on(Setting::Hints),
        }
    }

    pub(crate) fn now(&self) -> Now<'_> {
        Now {
            at: self.clock,
            zone: &self.zone,
        }
    }

    pub(crate) fn due(&mut self, now: Instant) -> Option<Vec<u8>> {
        let clock = Now {
            at: self.clock,
            zone: &self.zone,
        };
        self.notifier.due(&self.spaces, now, clock)
    }

    pub(crate) fn motion(&self) -> Motion {
        Motion {
            now: self.clock,
            is_on: self.has_motion,
        }
    }

    /// An update for a space that is gone is ignored.
    pub(crate) fn daemon(&mut self, number: u64, update: Update) {
        self.with_the_keys_kept(|app| app.take_update(number, update));
    }

    fn take_update(&mut self, number: u64, update: Update) {
        let is_shown = self.spaces.shown().number == number;
        let mut on_the_board = self.spaces.on_the_board().into_iter();
        let is_on_the_board = on_the_board.any(|space| space.number == number);
        if let Update::Message(message) = &update
            && is_shown
            && !matches!(message, Response::Error { .. })
        {
            let number = self.next_number();
            let shown = self.spaces.shown();
            let live = &shown.live;
            let is_about = |task| match message {
                // The daemon could not say meanwhile what it saw in the worktree.
                Response::Slots(_) => matches!(shown.link, Link::Lost(_)),
                // What helps can have to wait for the last two.
                Response::Snapshot { .. }
                | Response::ProjectStop { .. }
                | Response::NoRoom { .. } => true,
                // The task itself has it.
                Response::Event(recorded) if matches!(recorded.event, Event::ReasonsSeen(_)) => {
                    false
                }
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
                if let Some(merged) = space.merges_now(&message) {
                    self.notifier.add_merged(number, merged);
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

/// `needle` is folded already.
fn contains(overview: &Task, needle: &str, now: Now<'_>) -> bool {
    let has = |text: &str| fold(text).contains(needle);
    has(&overview.id.to_string())
        || { overview.issue.as_ref() }.is_some_and(|issue| has(&format!("#{}", issue.number)))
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
