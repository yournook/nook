//! Whether a task that no check failed can be trusted. What speaks against it is a
//! [`Signal`](event::Signal), and how much harm it does if it is wrong is its
//! [`Risk`](risk::event::Risk).

use event::{Signal, SignalKind};

pub use no_gate::NOTHING_CHECKED;

pub mod event;
pub mod no_gate;
pub mod risk;

const MORE: [&str; 2] = [", and ", " more: "];

/// The first cause is whole at the beginning, where also a client with little room shows it.
#[must_use]
pub fn reason_of(signals: &[Signal]) -> String {
    let mut details = signals.iter().map(|signal| &*signal.detail);
    let first = details.next().unwrap_or_default();
    let others: Vec<&str> = details.collect();
    if others.is_empty() {
        return first.to_owned();
    }
    let [and, more] = MORE;
    format!("{first}{and}{}{more}{}", others.len(), others.join(", "))
}

/// Whether a person who accepted the signals in `known` has nothing new to decide about these, which
/// were found after the base branch was brought in. What a gate says is always about the new commit.
#[must_use]
pub fn are_known(signals: &[Signal], known: &[Signal]) -> bool {
    let is_about_the_commit =
        |kind| matches!(kind, SignalKind::GateNotPassed | SignalKind::ResultChanged);
    { signals.iter() }.all(|signal| !is_about_the_commit(signal.kind) && known.contains(signal))
}

#[must_use]
pub fn first_cause(reason: &str) -> (&str, usize) {
    let [and, more] = MORE;
    let count = |text: &str| text.split_once(more)?.0.parse().ok();
    let mut places = reason.match_indices(and);
    let found = places.find_map(|(at, _)| Some((&reason[..at], count(&reason[at + and.len()..])?)));
    found.unwrap_or((reason, 0))
}

#[cfg(test)]
mod tests;
