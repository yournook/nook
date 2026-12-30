//! What is recorded about whether a task that no check failed can be trusted.
//!
//! What speaks against it is a [`Signal`](event::Signal), and how much harm it does if it is
//! wrong is its [`Risk`](risk::event::Risk).

use event::Signal;

pub use no_gate::NOTHING_CHECKED;

pub mod event;
pub mod no_gate;
pub mod risk;

/// What is between the first cause and how many others there are, and what is after that.
const MORE: [&str; 2] = [", and ", " more: "];

/// Why a task with `signals` needs a person. The first cause is whole at the beginning, where also
/// a client with little room shows it, and then it says how many others there are, and names them.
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

/// The first cause in a reason that [`reason_of`] made, and how many others there are.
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
