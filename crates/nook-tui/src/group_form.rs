//! The row in the dialog of a project that chooses its group.

use nook_client::text::one_line;
use nook_protocol::project::group::{GroupId, GroupKey, GroupName, NO_GROUP, ToGroup};

use crate::field::Field;
use crate::machine::ProjectKey;
use crate::space::Spaces;
use crate::text::{fold, sentence};

/// Where a project can go.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Choice {
    Existing(GroupId),
    /// Into a group that saving makes.
    New(GroupName),
    None,
}

#[derive(Debug)]
#[cfg_attr(test, derive(Clone))]
pub(crate) struct GroupRow {
    /// What the user looks for, which can be the name of a new group.
    pub(crate) find: Field,
    groups: Vec<(GroupId, GroupName)>,
    /// The group that the project is in.
    current: Option<GroupId>,
    /// What the user chose. It is kept by what it is, because another client can change the
    /// groups meanwhile.
    chosen: Option<Choice>,
    /// Whether it has the keys, and its list is open.
    pub(crate) has_keys: bool,
    /// The first row of the list that is shown.
    pub(crate) first_row: usize,
}

impl GroupRow {
    pub(crate) fn new(spaces: &Spaces, project: &ProjectKey) -> Self {
        let mut row = Self {
            find: Field::line(),
            groups: Vec::new(),
            current: None,
            chosen: None,
            has_keys: false,
            first_row: 0,
        };
        row.take_groups(spaces, project);
        row
    }

    /// Takes in the groups that there are now on the machine of `project`, which can go to no
    /// other one.
    pub(crate) fn take_groups(&mut self, spaces: &Spaces, project: &ProjectKey) {
        let groups = spaces.groups().iter();
        let groups = groups.filter(|it| it.id.machine == project.machine);
        let groups = groups.map(|it| (it.id.id.clone(), it.name.clone()));
        self.groups = groups.collect();
        self.current = spaces.group_of(project).map(|group| group.id.id.clone());
    }

    /// The rows of the list: the groups that have what was typed, a new one with that name if
    /// none looks like it, and none.
    pub(crate) fn rows(&self) -> Vec<Choice> {
        let typed = self.find.text().trim();
        let wanted = fold(typed);
        let groups = self.groups.iter();
        let groups = groups
            .filter(|(_, name)| fold(name.as_str()).contains(&wanted) || name.looks_like(typed));
        let mut rows: Vec<_> = groups.map(|(id, _)| Choice::Existing(id.clone())).collect();
        if self.exact().is_none() {
            rows.extend(typed.parse().ok().map(Choice::New));
        }
        rows.push(Choice::None);
        rows
    }

    /// The group whose name was typed.
    fn exact(&self) -> Option<Choice> {
        let mut groups = self.groups.iter();
        let found = groups.find(|(_, name)| name.looks_like(self.find.text()))?;
        Some(Choice::Existing(found.0.clone()))
    }

    fn current(&self) -> Choice {
        self.current.clone().map_or(Choice::None, Choice::Existing)
    }

    pub(crate) fn is_current(&self, choice: &Choice) -> bool {
        *choice == self.current()
    }

    /// What `enter` saves. Until the user chooses, it is the group that the project is in, or
    /// what fits best to what was typed.
    pub(crate) fn choice(&self) -> Choice {
        let rows = self.rows();
        if let Some(chosen) = self.chosen.as_ref().filter(|it| rows.contains(it)) {
            return chosen.clone();
        }
        if self.find.text().trim().is_empty() {
            return self.current();
        }
        self.exact().unwrap_or_else(|| rows[0].clone())
    }

    /// The place of the choice in `rows`.
    pub(crate) fn at(&self, rows: &[Choice]) -> usize {
        let choice = self.choice();
        rows.iter().position(|row| *row == choice).unwrap_or(0)
    }

    /// Moves the choice by `steps`. It stops at the ends.
    pub(crate) fn step(&mut self, steps: isize) {
        let at = self.at(&self.rows()).saturating_add_signed(steps);
        self.pick(at);
    }

    /// Chooses the row at `at`, or the last one if there are fewer.
    pub(crate) fn pick(&mut self, at: usize) {
        let mut rows = self.rows();
        let at = at.min(rows.len() - 1);
        self.chosen = Some(rows.swap_remove(at));
    }

    /// What was typed changes what the rows are.
    pub(crate) fn typed(&mut self) {
        self.chosen = None;
        self.first_row = 0;
    }

    /// What `choice` is called.
    pub(crate) fn label(&self, choice: &Choice) -> String {
        match choice {
            Choice::Existing(id) => {
                let found = self.groups.iter().find(|(other, _)| other == id);
                found.map_or_else(String::new, |(_, name)| one_line(name.as_str()))
            }
            Choice::New(name) => format!("New group “{}”", one_line(name.as_str())),
            Choice::None => sentence(NO_GROUP),
        }
    }

    /// Where the project is to go, or `None` if it stays where it is.
    pub(crate) fn change(&self) -> Option<ToGroup> {
        let choice = self.choice();
        if self.is_current(&choice) {
            return None;
        }
        Some(match choice {
            Choice::Existing(id) => ToGroup::Existing(GroupKey::Id(id)),
            Choice::New(name) => ToGroup::New(name),
            Choice::None => ToGroup::None,
        })
    }
}

#[cfg(test)]
mod tests;
