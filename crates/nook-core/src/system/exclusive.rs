//! The line in which the exclusive checks of every project wait for their turn.
//!
//! A [`Place`] leaves the line when it is dropped, so no way of ending can keep the turn. After a
//! restart the line is empty, and [`crate::run::recovery`] stops the checks that an earlier daemon
//! left behind before a task starts.

use std::collections::VecDeque;
use std::sync::Arc;

use tokio::sync::watch;

pub use nook_protocol::exclusive::*;

#[derive(Debug, Clone, Default)]
pub struct Line(Arc<watch::Sender<Places>>);

#[derive(Debug, Default)]
struct Places {
    next: u64,
    /// The one that has the turn is first.
    places: VecDeque<(u64, Holder)>,
}

#[derive(Debug)]
pub(crate) struct Place {
    line: Line,
    number: u64,
}

impl Line {
    pub(crate) fn join(&self, holder: Holder) -> Place {
        let mut number = 0;
        self.0.send_modify(|line| {
            number = line.next;
            line.next += 1;
            line.places.push_back((number, holder));
        });
        Place {
            line: self.clone(),
            number,
        }
    }
}

impl Place {
    /// `None` if this place has the turn.
    pub(crate) fn waits_for(&self) -> Option<Holder> {
        let line = self.line.0.borrow();
        let (number, holder) = line.places.front().expect("this place is in the line");
        (*number != self.number).then(|| holder.clone())
    }

    pub(crate) async fn ended(&self, holder: &Holder) {
        let mut line = self.line.0.subscribe();
        let is_over = |line: &Places| line.places.front().is_none_or(|(_, now)| now != holder);
        line.wait_for(is_over)
            .await
            .expect("this place keeps the line");
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        self.line.0.send_modify(|line| {
            line.places.retain(|(number, _)| *number != self.number);
        });
    }
}

#[cfg(test)]
mod tests;
