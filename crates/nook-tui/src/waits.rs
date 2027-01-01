//! How long the oldest request has no answer, and how long to rest before a machine that could not
//! be reached is tried again.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// Most answers over a slow network come earlier.
const NOTABLE: Duration = Duration::from_secs(3);

#[derive(Debug, Clone, Default)]
pub(crate) struct Waits(Arc<Mutex<Begun>>);

#[derive(Debug, Default)]
struct Begun {
    next: u64,
    /// The numbers only grow, so the first is the oldest.
    open: BTreeMap<u64, Instant>,
}

#[derive(Debug)]
pub(crate) struct Waiting {
    waits: Waits,
    number: u64,
}

impl Waits {
    pub(crate) fn begin(&self, now: Instant) -> Waiting {
        let mut begun = self.begun();
        let number = begun.next;
        begun.next += 1;
        begun.open.insert(number, now);
        drop(begun);
        Waiting {
            waits: self.clone(),
            number,
        }
    }

    pub(crate) fn notable(&self, now: Instant) -> Option<Duration> {
        let since = *self.begun().open.first_key_value()?.1;
        let waited = now.saturating_duration_since(since);
        (waited >= NOTABLE).then_some(waited)
    }

    fn begun(&self) -> MutexGuard<'_, Begun> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Drop for Waiting {
    fn drop(&mut self) {
        self.waits.begun().open.remove(&self.number);
    }
}

/// After the first failure, and at most. Each try is a login on the other machine, and some
/// machines lock out who tries too often.
const FIRST_REST: Duration = Duration::from_millis(500);
const LONGEST_REST: Duration = Duration::from_secs(8);

/// `Ok` if the machine was reached, but no daemon runs there.
pub(crate) type Failure = Result<(), String>;

#[derive(Debug, Default)]
pub(crate) struct Rest(Option<Resting>);

#[derive(Debug)]
struct Resting {
    until: Instant,
    length: Duration,
    failure: Failure,
}

impl Rest {
    /// `None` if it is time for another try.
    pub(crate) fn failure(&self, now: Instant) -> Option<Failure> {
        let resting = self.0.as_ref()?;
        (now < resting.until).then(|| resting.failure.clone())
    }

    /// Each failure doubles the rest, and a success ends it.
    pub(crate) fn after(&mut self, failure: Option<Failure>, now: Instant) {
        let last = self.0.take().map(|resting| resting.length);
        self.0 = failure.map(|failure| {
            let length = last.map_or(FIRST_REST, |last| (last * 2).min(LONGEST_REST));
            Resting {
                until: now + length,
                length,
                failure,
            }
        });
    }
}

#[cfg(test)]
mod tests;
