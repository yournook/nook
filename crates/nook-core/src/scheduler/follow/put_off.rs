//! What keeps the rules about closed pull requests from deciding now, although no person has to
//! solve it: GitHub could not read something, or a drop did not work and is tried again.
//!
//! This is only in memory, because it would be an event in each round otherwise. The details of
//! the task show it as long as it lasts, and after a restart the next round finds it again.

use std::collections::HashMap;
use std::sync::{MutexGuard, PoisonError};

use super::LONGEST_PAUSE;
use crate::project::ProjectName;
use crate::scheduler::Scheduler;
use crate::task::TaskId;

/// What keeps the rules from deciding, for each task that waits for one.
pub(in crate::scheduler) type PutOffs = HashMap<(ProjectName, TaskId), PutOff>;

/// What keeps the rules from deciding about one task.
#[derive(Debug, Default)]
pub(in crate::scheduler) struct PutOff {
    /// What GitHub could not read.
    pub(super) unread: Option<String>,
    /// The drop that did not work.
    drop: Option<FailedDrop>,
}

#[derive(Debug)]
struct FailedDrop {
    why: String,
    /// How often in a row.
    times: u32,
    /// How many rounds to leave out, because a try can run a teardown that takes long.
    pause: u32,
}

impl PutOff {
    /// How often in a row the drop failed, if it is to be tried in this round.
    pub(super) fn turn(&mut self) -> Option<u32> {
        match &mut self.drop {
            None => Some(0),
            Some(drop) if drop.pause > 0 => {
                drop.pause -= 1;
                None
            }
            Some(drop) => Some(drop.times),
        }
    }

    /// Notes that the drop did not work because of `why`. The next round tries again, and each
    /// further time takes longer.
    pub(super) fn fail(&mut self, why: String) {
        let times = self.drop.as_ref().map_or(0, |drop| drop.times);
        self.drop = Some(FailedDrop {
            why,
            times: times + 1,
            pause: 2_u32.saturating_pow(times).min(LONGEST_PAUSE) - 1,
        });
    }

    /// Forgets the drop, because it was done or because no rule asks for it now.
    pub(super) fn forget_drop(&mut self) {
        self.drop = None;
    }
}

impl Scheduler {
    pub(super) fn put_offs(&self) -> MutexGuard<'_, PutOffs> {
        let lock = self.0.put_offs.lock();
        lock.unwrap_or_else(PoisonError::into_inner)
    }

    /// Why no rule has decided about the task `id` yet, if something is in the way that Nook
    /// tries again.
    pub(in crate::scheduler) fn why_put_off(
        &self,
        project: &ProjectName,
        id: TaskId,
    ) -> Option<String> {
        let put_offs = self.put_offs();
        let put_off = put_offs.get(&(project.clone(), id))?;
        let drop = put_off.drop.as_ref().map(|drop| &drop.why);
        drop.or(put_off.unread.as_ref()).cloned()
    }
}

#[cfg(test)]
mod tests {
    use super::PutOff;

    /// The rounds of 30 in which a drop that never works is tried.
    #[test]
    fn a_drop_that_fails_is_tried_less_and_less_often_until_it_is_forgotten() {
        let mut put_off = PutOff::default();
        let mut tried = Vec::new();
        for round in 0..30 {
            if let Some(times) = put_off.turn() {
                assert_eq!(times as usize, tried.len());
                tried.push(round);
                put_off.fail("the disk is full".to_owned());
            }
        }
        assert_eq!(tried, [0, 1, 3, 7, 15, 25]);

        put_off.forget_drop();
        assert_eq!(put_off.turn(), Some(0));
    }
}
