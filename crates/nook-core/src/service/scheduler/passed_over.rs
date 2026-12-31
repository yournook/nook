//! The projects that were passed over when the queued tasks were started, because something of them
//! could not be read, for example while a disk is away. What starts queued tasks may never come
//! again, so all is tried again until none is noted.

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
    count: u64,
    projects: HashMap<ProjectName, (u64, String)>,
}

impl PassedOver {
    fn notes(&self) -> MutexGuard<'_, Notes> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Returns whether the project was not yet noted for this reason.
    pub(super) fn add(&self, project: &ProjectName, why: &str) -> bool {
        let mut notes = self.notes();
        notes.count += 1;
        let entry = (notes.count, why.to_owned());
        let before = notes.projects.insert(project.clone(), entry);
        before.is_none_or(|(_, before)| before != why)
    }

    pub(super) fn count(&self) -> u64 {
        self.notes().count
    }

    /// Call this after a look at every project since `count`. What another one noted meanwhile
    /// stays.
    pub(super) fn forget_until(&self, count: u64) {
        self.notes().projects.retain(|_, (noted, _)| *noted > count);
    }

    pub(super) fn is_empty(&self) -> bool {
        self.notes().projects.is_empty()
    }
}

impl Scheduler {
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
