//! What a person looks at: a file, a gate, or something else, with every reason that is about it.
//! Every client shows these, and all numbers count them, see
//! `docs/task-model.md#what-there-is-to-look-at`.

use std::collections::BTreeSet;

use super::ReasonId;
use crate::cause::{Cause, NeedsYou, Place};
use crate::event::{Signal, Subject};
use crate::status::TaskDetails;

/// One reason for which a task needs a person.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why<'a> {
    Signal(&'a Signal),
    /// With its place among the causes of its kind.
    Cause(&'a Cause, usize),
}

impl Why<'_> {
    #[must_use]
    pub fn id(&self, details: &TaskDetails) -> ReasonId {
        match self {
            Self::Signal(signal) => ReasonId::of_signal(signal),
            Self::Cause(cause, _) => ReasonId::of_cause(details, cause),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Thing<'a> {
    File(&'a str),
    /// At least two.
    Files(BTreeSet<&'a str>),
    Gate(&'a str),
    /// It is not known to be the same as anything else.
    Other,
}

/// The reasons in the order of the daemon, and at least one. What they are about stands where the
/// first of them does.
pub type Whys<'a> = Vec<Why<'a>>;

#[must_use]
pub fn things<'a>(details: &'a TaskDetails, needs_you: &'a NeedsYou) -> Vec<Whys<'a>> {
    let mut all = Vec::new();
    for (at, cause) in needs_you.causes.iter().enumerate() {
        if cause.kind.is_about_signals() && !details.signals.is_empty() {
            all.extend(details.signals.iter().map(Why::Signal));
        } else {
            let before = needs_you.causes[..at].iter();
            let nth = before.filter(|other| other.kind == cause.kind).count();
            all.push(Why::Cause(cause, nth));
        }
    }
    together(all, |why| match why {
        Why::Signal(signal) => of_signal(signal),
        Why::Cause(cause, _) => of_cause(details, cause),
    })
}

/// Those that an approval accepts.
#[must_use]
pub fn things_to_approve(signals: &[Signal]) -> Vec<Vec<&Signal>> {
    together(signals.iter().collect(), |signal| of_signal(signal))
}

fn together<'a, T: Copy>(all: Vec<T>, of: impl Fn(T) -> Thing<'a>) -> Vec<Vec<T>> {
    let mut things: Vec<(Thing<'_>, Vec<T>)> = Vec::new();
    for it in all {
        let thing = of(it);
        let same = things.iter_mut().find(|(other, _)| *other == thing);
        match same.filter(|_| thing != Thing::Other) {
            Some((_, same)) => same.push(it),
            None => things.push((thing, vec![it])),
        }
    }
    things.into_iter().map(|(_, same)| same).collect()
}

fn of_signal(signal: &Signal) -> Thing<'_> {
    match &signal.subject {
        Some(Subject::File { path, .. }) => Thing::File(path),
        Some(Subject::Check { name }) => Thing::Gate(name),
        _ => Thing::Other,
    }
}

/// What shows it first. A cause that names several logs, or a log and files, is about none of them
/// alone.
fn of_cause<'a>(details: &'a TaskDetails, cause: &'a Cause) -> Thing<'a> {
    // The page and the worktree only say where more is.
    let is_shown = |place: &&Place| !matches!(place, Place::Page { .. } | Place::Worktree { .. });
    let places: Vec<&Place> = cause.look_at.iter().filter(is_shown).collect();
    if let [Place::Log { files, .. }] = places[..] {
        let mut logs = details.logs.iter().filter(|log| log.is_gate());
        let gate = logs.find(|log| files.first() == Some(&log.stdout));
        return gate.map_or(Thing::Other, |gate| Thing::Gate(&gate.name));
    }
    let paths = places.iter().map(|place| match place {
        Place::File { path, .. } => Some(path.as_str()),
        _ => None,
    });
    let paths: Option<BTreeSet<&str>> = paths.collect();
    match paths {
        Some(paths) if paths.len() > 1 => Thing::Files(paths),
        Some(paths) => paths.first().map_or(Thing::Other, |path| Thing::File(path)),
        None => Thing::Other,
    }
}

#[cfg(test)]
mod tests;
