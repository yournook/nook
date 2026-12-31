//! Which task is chosen, and which details are open.

use nook_client::clock::Now;
use nook_protocol::board::Group;
use nook_protocol::config::Kind;
use nook_protocol::task::{Task, TaskId};

use super::{App, Bottom, Layout, Link, contains};
use crate::details::{Details, Told};
use crate::keys::name;
use crate::machine::ProjectKey;
use crate::project_group::Entry;
use crate::reader::Reading;
use crate::text::fold;
use crate::ui_settings::{KeyAction, Keys, Window};

impl App {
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
            let project = self.spaces.shown().project.clone();
            self.details = Some(Details::new(project, reading));
        }
    }

    /// Makes the open details fit what was read and what is chosen.
    pub(crate) fn settle_details(&mut self) {
        self.settle_the_project();
        self.look_at_selected();
        let number = self.next_number();
        if let Some(details) = &mut self.details {
            let on = &self.machines[details.project.machine];
            details.tell(Told {
                names_accounts: Kind::all().any(|kind| on.accounts.has_several(kind)),
                machine: on.machine.clone(),
            });
            let now = Now {
                at: self.clock,
                zone: &self.zone,
            };
            let live = &self.spaces.shown().live;
            let keys = &self.settings.keys().on(Window::Details);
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
            let says = waits_for_you(id, self.settings.keys());
            self.tell(Bottom::Message(says));
        } else {
            self.open_talk(id);
        }
    }

    /// Shows the board of `project`, as [`Self::show_entry`] does.
    pub(crate) fn show(&mut self, project: &ProjectKey) {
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
        if self.bottom.has_field() {
            self.bottom = Bottom::Keys;
        }
        // The dialogs are about a task of the board that is left.
        self.form = None;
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
pub(crate) fn waits_for_you(task: TaskId, keys: &Keys) -> String {
    let opens = name(keys, KeyAction::TalkToTask);
    format!("The agent of task {task} waits for you. On the board, {opens} opens the conversation.")
}
