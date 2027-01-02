//! Whether a task that no check failed can be trusted. What speaks against it is a
//! [`Signal`](event::Signal), and how much harm it does if it is wrong is its
//! [`Risk`](risk::event::Risk).

use event::{Signal, SignalKind, Subject};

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
    let mut left: Vec<_> = known.iter().map(without_lines).collect();
    signals.iter().all(|signal| {
        let signal = without_lines(signal);
        let at = left.iter().position(|it| *it == signal);
        // Each of them is known once, so a second one that looks the same is new.
        !is_about_the_commit(signal.kind) && at.map(|at| left.swap_remove(at)).is_some()
    })
}

/// What others add above a place moves it to another line, and it is the same place.
fn without_lines(signal: &Signal) -> Signal {
    let mut signal = signal.clone();
    match &mut signal.subject {
        Some(subject @ Subject::File { line: Some(_), .. }) => {
            let place = subject.to_string();
            if let Subject::File { path, line } = subject {
                signal.detail = signal.detail.replace(&place, path);
                *line = None;
            }
        }
        Some(Subject::MovedTests { tests }) => {
            for test in tests {
                test.from.line = 0;
                test.to.line = 0;
            }
        }
        _ => {}
    }
    signal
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
