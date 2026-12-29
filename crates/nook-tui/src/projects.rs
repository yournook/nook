//! The list of projects: which side has the keys, what its keys and the mouse do,
//! and where a task began to need the user.

use nook_core::project::ProjectName;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::app::{App, Bottom, Group, LeaveKey, around};
use crate::input::LETTER_HINT;
use crate::last::Last;
use crate::project_form::Change;
use crate::project_group::{Digits, Entry};
use crate::talk_to::lead_of;
use crate::terminal::Keyboard;

/// How wide the list is, with its rule at the right edge.
pub(crate) const LIST_WIDTH: u16 = 22;

/// The width from which the list stands beside the board. Below it, the list is
/// over the board while it has the keys.
pub(crate) const DOCK_WIDTH: u16 = 118;

/// What the list of projects remembers apart from the projects.
#[derive(Debug)]
#[cfg_attr(test, derive(Clone))]
pub(crate) struct ProjectList {
    /// Whether the user hid the list that stands beside the board.
    hidden: bool,
    /// Whether the screen was wide enough to have the list beside the board the
    /// last time it was drawn.
    pub(crate) is_wide: bool,
    /// The first project that is shown.
    pub(crate) scroll: usize,
}

impl Default for ProjectList {
    fn default() -> Self {
        Self {
            hidden: false,
            is_wide: true,
            scroll: 0,
        }
    }
}

/// What is going on in the projects other than the shown one.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Elsewhere {
    /// How many tasks need the user.
    pub(crate) waiting: usize,
    /// Whether a task began to need the user in one of them since its board was
    /// last open.
    pub(crate) is_marked: bool,
}

impl App {
    /// Whether the keys go to the list of projects. With no project, they always do.
    pub(crate) fn list_has_keys(&self) -> bool {
        self.choosing.is_some() || self.spaces.is_empty()
    }

    /// Whether the list stands beside the board.
    pub(crate) fn is_docked(&self) -> bool {
        self.projects.is_wide && (!self.projects.hidden || self.spaces.is_empty())
    }

    /// Whether the list is drawn: beside the board, or over it while it has the
    /// keys.
    pub(crate) fn shows_the_list(&self) -> bool {
        self.is_docked() || (!self.projects.is_wide && self.list_has_keys())
    }

    /// The tasks that need the user in the projects other than the shown one.
    pub(crate) fn elsewhere(&self) -> Elsewhere {
        let on_the_board = self.spaces.on_the_board();
        let shown: Vec<u64> = on_the_board.iter().map(|space| space.number).collect();
        let others = self.spaces.iter();
        let others = others.filter(|space| !shown.contains(&space.number));
        let mut elsewhere = Elsewhere {
            waiting: 0,
            is_marked: false,
        };
        for space in others {
            elsewhere.waiting += space.counts().of_group(Group::NeedsYou);
            elsewhere.is_marked |= space.is_marked;
        }
        elsewhere
    }

    /// Whether the board with the tasks of `project` is open: it is shown, and the keys are
    /// on the board or on the list that was left from this board. A task that begins to
    /// need the user there is seen at once. A board that the user may only pass is not open.
    pub(crate) fn is_open(&self, project: &ProjectName) -> bool {
        if self.passes_the_board() {
            return false;
        }
        let shown = self.spaces.shown_entry();
        let is_shown = self.choosing.as_ref().is_none_or(|before| *before == shown);
        let mut spaces = self.spaces.spaces_of(&shown).into_iter();
        is_shown && spaces.any(|space| space.project == *project)
    }

    /// Whose board is open and which groups are folded, if that is not as it was the last
    /// time. While the list has the keys, it is the board that was left for the list, so
    /// that moving past a project does not count.
    ///
    /// Another card of the same group does not count either, so that moving over its board
    /// writes nothing. [`Self::open_at_the_end`] tells the last one.
    pub(crate) fn newly_open(&mut self) -> Option<Last> {
        if self.spaces.is_empty() {
            return None;
        }
        let open = { self.choosing.clone() }.unwrap_or_else(|| self.spaces.shown_entry());
        let spaces = self.spaces.spaces_of(&open);
        let chosen = self.spaces.project_chosen_in(&open);
        let group = match open {
            Entry::Group(id) => Some(id),
            Entry::Project(_) => None,
        };
        // Before the tasks are there, no card is chosen, and the one from before still counts.
        let told = self.told_open.as_ref().filter(|told| told.group == group);
        let told = told.and_then(|told| { spaces.iter() }.find(|it| it.project == told.project));
        let project = chosen.or(told.or(spaces.first()).copied())?;
        let last = Last {
            project: project.project.clone(),
            group,
            folded: self.spaces.folded(),
        };
        let is_told = self.told_open.as_ref().is_some_and(|told| {
            (&told.group, &told.folded) == (&last.group, &last.folded)
                && spaces.iter().any(|space| space.project == told.project)
        });
        if is_told {
            return None;
        }
        self.told_open = Some(last);
        self.told_open.clone()
    }

    /// What [`Self::newly_open`] gave last, and the same with the project of the card that is
    /// chosen now on the board of the group, if that is another one.
    pub(crate) fn open_at_the_end(&self) -> Option<(&Last, Last)> {
        let told = self.told_open.as_ref()?;
        let group = Entry::Group(told.group.clone()?);
        let project = self.spaces.project_chosen_in(&group)?.project.clone();
        (project != told.project).then(|| {
            let last = Last {
                project,
                ..told.clone()
            };
            (told, last)
        })
    }

    /// Gives the keys to the list, which is opened if it was hidden.
    pub(crate) fn give_the_list_the_keys(&mut self) {
        if self.list_has_keys() {
            return;
        }
        self.projects.hidden = false;
        self.choosing = Some(self.spaces.shown_entry());
        // No field can be open while the list has the keys.
        if self.bottom.asks() {
            self.bottom = Bottom::Keys;
        }
    }

    /// Gives the keys to the board that is shown, which is then open.
    pub(crate) fn give_the_board_the_keys(&mut self) {
        self.choosing = None;
        self.look_at_the_board();
    }

    /// Takes the marks of the projects on the board away if the board has the keys. One that
    /// the user may only pass keeps them for now.
    pub(crate) fn look_at_the_board(&mut self) {
        if self.choosing.is_some() || self.passes_the_board() {
            return;
        }
        let on_the_board = self.spaces.on_the_board();
        let shown: Vec<u64> = on_the_board.iter().map(|space| space.number).collect();
        for number in shown {
            if let Some(space) = self.spaces.by_number_mut(number) {
                space.is_marked = false;
            }
        }
    }

    /// `b` on the board hides the list that stands beside it, or shows it. Where
    /// the list can only be over the board, it gives the keys to it.
    pub(crate) fn switch_the_list(&mut self) {
        if self.projects.is_wide {
            self.projects.hidden = !self.projects.hidden;
        } else {
            self.give_the_list_the_keys();
        }
    }

    /// Shows what is `steps` rows on in the list. It stops at the ends.
    pub(crate) fn show_nearby(&mut self, steps: isize) {
        let shown = self.spaces.shown_entry();
        let rows = self.spaces.rows();
        let from = rows.iter().position(|row| row.entry == shown).unwrap_or(0);
        self.show_at(from.saturating_add_signed(steps));
    }

    /// Shows what is in the row at `place`, or in the last one if there are fewer.
    fn show_at(&mut self, place: usize) {
        let rows = self.spaces.rows();
        if let Some(row) = rows.get(place).or(rows.last()) {
            self.show_entry(&row.entry);
        }
    }

    /// Does what `ctrl` with `code` does on the board and in the list. `ctrl+p` goes from one
    /// to the other. `ctrl+j` and `ctrl+k`, or the arrows with ctrl, show the next or the
    /// previous group or project, and a digit the one with that number: there, the keys stay
    /// where they are. `typed` are the digits that came just before, also with ctrl.
    ///
    /// Without exact keys, a digit does nothing: other keys arrive as one, such as `ctrl+/` as
    /// `ctrl+7`.
    pub(crate) fn projects_control(&mut self, code: KeyCode, typed: Option<Digits>) {
        match code {
            KeyCode::Char('j') | KeyCode::Down => self.show_nearby(1),
            KeyCode::Char('k') | KeyCode::Up => self.show_nearby(-1),
            KeyCode::Char(digit @ '0'..='9') if self.keyboard == Keyboard::Exact => {
                self.number_in_the_list(typed, digit, true);
            }
            KeyCode::Char('p') if self.list_has_keys() => return self.go_back(),
            KeyCode::Char('p') => return self.give_the_list_the_keys(),
            _ if self.list_has_keys() => return,
            _ => return self.half_page(code),
        }
        if self.choosing.is_none() {
            self.give_the_board_the_keys();
        }
    }

    /// Goes back to what was shown before the list got the keys, and gives the keys to
    /// its board. If that is gone, what is shown stays.
    fn go_back(&mut self) {
        if let Some(before) = self.choosing.clone() {
            self.show_entry(&before);
        }
        self.give_the_board_the_keys();
    }

    /// Shows the next project, going round, that has a task that needs the user, and
    /// chooses its first one, or its last one if `forward` is false. Returns whether
    /// there is such a project.
    pub(crate) fn go_to_a_project_that_needs_you(&mut self, forward: bool) -> bool {
        let places = (0..self.spaces.len()).collect();
        let found = around(places, Some(self.spaces.position()), forward)
            .into_iter()
            .find_map(|place| {
                let space = self.spaces.nth(place)?;
                let board = space.board();
                let waiting = board.column(Group::NeedsYou);
                let task = if forward {
                    waiting.first()
                } else {
                    waiting.last()
                };
                Some((space.project.clone(), *task?))
            });
        let Some((project, task)) = found else {
            return false;
        };
        self.show(&project);
        self.give_the_board_the_keys();
        self.spaces.shown_mut().select(task);
        true
    }

    /// Does what `key` does while the list has the keys. This is the only match
    /// that handles them: a key that is not here does nothing, so that none can act
    /// on a task. `typed` are the digits that came just before.
    pub(crate) fn projects_key(&mut self, key: KeyEvent, typed: Option<Digits>) {
        if !key.modifiers.difference(KeyModifiers::SHIFT).is_empty() {
            return;
        }
        match key.code {
            KeyCode::Char('q') => self.bottom = Bottom::Leave(LeaveKey::Q),
            KeyCode::Char('j') | KeyCode::Down => self.show_nearby(1),
            KeyCode::Char('k') | KeyCode::Up => self.show_nearby(-1),
            KeyCode::Char('g') | KeyCode::Home => self.show_at(0),
            KeyCode::Char('G') | KeyCode::End => self.show_at(usize::MAX),
            // No number has a zero in it, so one says so and changes nothing.
            KeyCode::Char(digit @ '0'..='9') => self.number_in_the_list(typed, digit, false),
            KeyCode::Char('z') => self.fold_chosen(),
            KeyCode::Enter | KeyCode::Char('l') | KeyCode::Right => self.give_the_board_the_keys(),
            KeyCode::Esc | KeyCode::Char('h') | KeyCode::Left => self.go_back(),
            KeyCode::Char('b') => {
                // The list that stands beside the board goes away. Where it is over
                // the board, it is closed, which `enter` does too.
                self.projects.hidden |= self.projects.is_wide && !self.spaces.is_empty();
                self.give_the_board_the_keys();
            }
            KeyCode::Char('i') if self.spaces.is_empty() => {
                let said = "Without a project, there is no lead. n adds a project.";
                self.bottom = Bottom::Message(said.to_owned());
            }
            KeyCode::Char('i') => self.open_lead(lead_of(self.spaces.shown_entry())),
            KeyCode::Char('u') => self.open_usage(),
            KeyCode::Char(' ') => self.menu = Some(0),
            KeyCode::Char('?') => self.open_help(),
            KeyCode::Char('n') => self.open_project_form(Change::Add),
            // Without a project, no dialog opens about one.
            KeyCode::Char('e') => {
                let change = match self.spaces.shown_entry() {
                    Entry::Project(project) => Change::Rename(project),
                    Entry::Group(id) => Change::RenameGroup(id),
                };
                self.open_project_form(change);
            }
            KeyCode::Char('s') if self.spaces.shown_group().is_some() => {
                let said = "Choose one project of the group to stop or start it.";
                self.bottom = Bottom::Message(said.to_owned());
            }
            KeyCode::Char('s') => {
                let space = self.spaces.shown();
                let project = space.project.clone();
                self.open_project_form(match space.live.stop() {
                    Some(_) => Change::Start(project),
                    None => Change::Stop(project),
                });
            }
            KeyCode::Char('r') => self.allow_retries_of_chosen(),
            KeyCode::Char('D') => {
                let change = match self.spaces.shown_entry() {
                    Entry::Project(project) => Change::Remove(project),
                    Entry::Group(id) => Change::RemoveGroup(id),
                };
                self.open_project_form(change);
            }
            KeyCode::Char(char) if !char.is_ascii() => {
                self.bottom = Bottom::Wrong(LETTER_HINT.to_owned());
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests;
