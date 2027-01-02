//! The places that a board is for, in the order of the list beside it, and their numbers, which are
//! those of the terminal UI.

use std::time::Instant;

use nook_client::places::{DIGITS_GO_ON, Place, rows};
use nook_protocol::project::ProjectName;
use nook_protocol::protocol::GroupId;

use crate::snapshot::{Scope, Snapshot};

pub type Row = nook_client::places::Row<ProjectName, GroupId>;

impl From<Place<ProjectName, GroupId>> for Scope {
    fn from(place: Place<ProjectName, GroupId>) -> Self {
        match place {
            Place::Project(name) => Self::Project(name),
            Place::Group(id) => Self::Group(id),
        }
    }
}

impl Snapshot {
    /// Every project and every group. What needs the person everywhere stands before them, with the
    /// number 0.
    #[must_use]
    pub fn places(&self) -> Vec<Row> {
        let groups: Vec<(GroupId, Vec<ProjectName>)> = { self.groups.iter() }
            .map(|group| {
                let known = { group.projects.iter() }.filter(|name| self.project(name).is_some());
                (group.id.clone(), known.cloned().collect())
            })
            .collect();
        let projects = self.projects.iter().map(|project| &project.key.project);
        rows(projects, |project| {
            let group = groups.iter().find(|(_, members)| members.contains(project));
            group.map(|(id, members)| (id.clone(), &members[..]))
        })
    }
}

/// The number that a person types to go to a place, one digit at a time.
#[derive(Debug, Default)]
pub struct Digits {
    /// So far, and when the first one came.
    typed: Option<(String, Instant)>,
}

impl Digits {
    /// Where to go. It does not wait: `1` shows the group 1, and a `1` after that its first project.
    /// `Err` says that nothing has the number.
    pub fn press(
        &mut self,
        digit: char,
        now: Instant,
        snapshot: &Snapshot,
    ) -> Result<Scope, String> {
        let typed = { self.typed.take() }
            .filter(|(_, since)| now.saturating_duration_since(*since) < DIGITS_GO_ON);
        // No other number has a zero in it.
        if digit == '0' {
            return Ok(Scope::All);
        }
        let (mut number, since) = typed.unwrap_or_else(|| (String::new(), now));
        number.push(digit);
        let wanted = number.parse().ok();
        let row = { snapshot.places().into_iter() }
            .find(|row| row.number.is_some() && row.number == wanted);
        let found = row.map(|row| row.place);
        let says = format!("Nothing has the number {number}.");
        if !matches!(found, Some(Place::Project(_))) {
            self.typed = Some((number, since));
        }
        found.map(Scope::from).ok_or(says)
    }

    /// The person did something else, so that the next digit begins a new number.
    pub fn forget(&mut self) {
        self.typed = None;
    }
}

#[cfg(test)]
mod tests;
