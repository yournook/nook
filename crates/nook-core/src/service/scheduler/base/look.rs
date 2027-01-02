//! Looking whether the base branch here is another one, for everybody who wants to know. Nobody
//! tells nook of a `git pull`.

use std::collections::HashMap;
use std::sync::{MutexGuard, PoisonError};
use std::time::Duration;

use nook_protocol::base::BaseStatus;
use tokio::sync::watch;
use tokio::time::sleep;

use super::super::Scheduler;
use crate::repository::project::ProjectName;

/// The pause between two looks. Each one reads a few files.
const PAUSE: Duration = Duration::from_secs(2);

/// After looks that fail again and again, as with a repository on a disk that is gone.
const LONGEST: Duration = Duration::from_mins(1);

/// What the last look found. The outer one is `None` until the first has ended, and the inner one
/// if it failed.
pub(crate) type FoundBase = Option<Option<BaseStatus>>;

/// Those that somebody waits for.
pub(in super::super) type Looks = HashMap<ProjectName, watch::Sender<FoundBase>>;

impl Scheduler {
    /// One look serves all who wait for the same project.
    pub(crate) fn watch_base(&self, project: &ProjectName) -> watch::Receiver<FoundBase> {
        let mut looks = self.base_looks();
        if let Some(found) = looks.get(project) {
            return found.subscribe();
        }
        let (tell, found) = watch::channel(None);
        looks.insert(project.clone(), tell.clone());
        tokio::spawn(self.clone().look_at_base(project.clone(), tell));
        found
    }

    async fn look_at_base(self, project: ProjectName, tell: watch::Sender<FoundBase>) {
        let mut changes = self.0.base_changed.subscribe();
        let mut pause = PAUSE;
        loop {
            // Before the look, so that a later change leads to another one.
            changes.borrow_and_update();
            let now = self.base_status(&project).await;
            pause = pause_after(pause, now.is_some());
            let now = Some(now);
            tell.send_if_modified(|last| {
                let is_new = *last != now;
                *last = now;
                is_new
            });
            tokio::select! {
                _ = changes.changed() => {}
                () = sleep(pause) => {}
                () = tell.closed() => {}
            }
            let mut looks = self.base_looks();
            if tell.is_closed() {
                looks.remove(&project);
                return;
            }
        }
    }

    fn base_looks(&self) -> MutexGuard<'_, Looks> {
        self.0
            .base_looks
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }
}

fn pause_after(last: Duration, has_worked: bool) -> Duration {
    if has_worked {
        PAUSE
    } else {
        (last * 2).min(LONGEST)
    }
}

#[cfg(test)]
mod tests;
