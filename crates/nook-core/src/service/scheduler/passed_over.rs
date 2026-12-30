//! The projects that were passed over when the queued tasks were started, because their database,
//! their repository, or their settings could not be read, for example while a disk is away.
//!
//! What starts queued tasks, such as the end of another one, may never come again. So each project
//! that was passed over is noted, and all is tried again until none is.

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use tokio::time::sleep;

use super::Scheduler;
use crate::repository::project::ProjectName;

#[derive(Debug, Default)]
pub(super) struct PassedOver(Mutex<Notes>);

#[derive(Debug, Default)]
struct Notes {
    /// How many times a project was passed over.
    count: u64,
    /// The last count of each project, and why.
    projects: HashMap<ProjectName, (u64, String)>,
}

impl PassedOver {
    fn notes(&self) -> MutexGuard<'_, Notes> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Notes that `project` was passed over. Returns whether it was not yet for this reason.
    pub(super) fn add(&self, project: &ProjectName, why: &str) -> bool {
        let mut notes = self.notes();
        notes.count += 1;
        let entry = (notes.count, why.to_owned());
        let before = notes.projects.insert(project.clone(), entry);
        before.is_none_or(|(_, before)| before != why)
    }

    /// How many times a project was passed over until now.
    pub(super) fn count(&self) -> u64 {
        self.notes().count
    }

    /// Forgets what was noted up to `count`. This is for one that has looked at every project since
    /// then, and noted again those that it passed over. What another one noted meanwhile stays.
    pub(super) fn forget_until(&self, count: u64) {
        self.notes().projects.retain(|_, (noted, _)| *noted > count);
    }

    pub(super) fn is_empty(&self) -> bool {
        self.notes().projects.is_empty()
    }
}

impl Scheduler {
    /// Tries again each time `interval` has passed to start the queued tasks, while a project was
    /// passed over. Never returns.
    pub(crate) async fn start_passed_over(self, interval: Duration) {
        loop {
            sleep(interval).await;
            if !self.0.passed_over.is_empty() {
                self.start_queued().await;
            }
        }
    }
}

#[cfg(test)]
mod tests;
