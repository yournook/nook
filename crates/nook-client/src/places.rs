//! The list of projects and their groups, and the numbers that choose one of them.

use std::time::Duration;

/// A digit that comes later begins a new number.
pub const DIGITS_GO_ON: Duration = Duration::from_secs(2);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Place<P, G> {
    Project(P),
    Group(G),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row<P, G> {
    pub place: Place<P, G>,
    /// That of a project in a group has two digits, and the first one is the number of the group.
    /// `None` beyond nine places, or nine projects in a group.
    pub number: Option<u8>,
    pub is_member: bool,
}

/// `group_of` a project has at least that project.
pub fn rows<'a, P: Clone + PartialEq + 'a, G>(
    projects: impl IntoIterator<Item = &'a P>,
    group_of: impl Fn(&P) -> Option<(G, &'a [P])>,
) -> Vec<Row<P, G>> {
    let mut rows = Vec::new();
    let mut places = 0;
    for project in projects {
        let (place, members) = match group_of(project) {
            // A group stands where its first project would.
            Some((_, members)) if members.first() != Some(project) => continue,
            Some((group, members)) => (Place::Group(group), members),
            None => (Place::Project(project.clone()), &[][..]),
        };
        places += 1;
        rows.push(Row {
            place,
            number: number(places, None),
            is_member: false,
        });
        rows.extend((1..).zip(members).map(|(at, member)| Row {
            place: Place::Project(member.clone()),
            number: number(places, Some(at)),
            is_member: true,
        }));
    }
    rows
}

/// Both `place` and `member` count from 1.
fn number(place: usize, member: Option<usize>) -> Option<u8> {
    let digit = |it| u8::try_from(it).ok().filter(|digit| *digit <= 9);
    let first = digit(place)?;
    match member {
        None => Some(first),
        Some(member) => Some(first * 10 + digit(member)?),
    }
}

#[cfg(test)]
mod tests;
