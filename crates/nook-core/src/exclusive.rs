//! The line in which the exclusive checks of every project wait for their turn.
//!
//! The first in the line has the turn, and the others follow in the order in which
//! they came. A [`Place`] leaves the line when it is dropped, whether its check ran,
//! could not start, or only waited, so no way of ending can keep the turn.
//!
//! The daemon has one line, in its memory. After a restart it is empty, and the
//! checks that an earlier daemon left behind are stopped before a task starts, see
//! [`crate::recovery`].

use std::collections::VecDeque;
use std::sync::Arc;

use tokio::sync::watch;

use crate::project::ProjectName;
use crate::task::TaskId;

/// A task, with its project, because IDs are only unique within one. Without an ID, it is
/// the [trial](crate::trial) of the project, which has at most one at a time.
pub(crate) type Holder = (ProjectName, Option<TaskId>);

/// The line. Clones share the same one.
#[derive(Debug, Clone, Default)]
pub struct Line(Arc<watch::Sender<Places>>);

#[derive(Debug, Default)]
struct Places {
    /// The number that the next place gets.
    next: u64,
    /// The number and the task of every place, with the one that has the turn first.
    places: VecDeque<(u64, Holder)>,
}

/// A place in the line, until it is dropped.
#[derive(Debug)]
pub(crate) struct Place {
    line: Line,
    number: u64,
}

impl Line {
    /// Takes the last place for `holder`.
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
    /// The task that has the turn, or `None` if this place has it.
    pub(crate) fn waits_for(&self) -> Option<Holder> {
        let line = self.line.0.borrow();
        let (number, holder) = line.places.front().expect("this place is in the line");
        (*number != self.number).then(|| holder.clone())
    }

    /// Completes once the turn is no longer that of `holder`.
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
